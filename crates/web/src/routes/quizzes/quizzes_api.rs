//! `Quizzes::QuizzesApiController` (`index`, `show`, `destroy`, `reorder`,
//! `validate_access_code`) and `Quizzes::QuizIpFiltersController#index`.
//!
//! Note: `PUT /api/v1/courses/{id}/quizzes` is registered by `routes/courses.rs`
//! (`new_quizzes_selection_update`), so `quizzes.rs` registers `.json` for
//! collection routes and all `/{id}` + sub-resource routes without colliding.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as YamlValue};
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    QuizJsonOpts, accepts_jsonapi, eval_course_perms, eval_quiz_rights, group_overrides_by_quiz,
    load_course_perm, parse_id, quiz_visible_to_user, quizzes_tab_enabled, serialize_quiz_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

pub async fn index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve(app, req, move |call| {
        index_action(call, course_id, lang, jsonapi)
    })
    .await
}

pub async fn create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        create_action(call, course_id, lang, jsonapi)
    })
    .await
}

pub async fn show(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve(app, req, move |call| {
        show_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn update(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        update_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let jsonapi = accepts_jsonapi(req.headers());
    api::serve_json(app, req, move |call| {
        destroy_action(call, course_id, quiz_id, lang, jsonapi)
    })
    .await
}

pub async fn reorder(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        reorder_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn validate_access_code(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        validate_access_code_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn ip_filters_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        ip_filters_action(call, course_id, quiz_id, lang)
    })
    .await
}

async fn index_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    jsonapi: bool,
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
    if !quizzes_tab_enabled(&call, &mut perm, &course, me).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    if jsonapi {
        return Err(Fallback("quizzes_api index jsonapi"));
    }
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
    if qdb::course_has_master_course(pool, course.id).await? {
        return Err(Fallback("quizzes_api index master course"));
    }

    let search = call.params.get("search_term").filter(|s| !s.is_empty());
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

    let base_url = format!("{}/api/v1/courses/{}/quizzes", call.origin, course.id);
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `POST /api/v1/courses/{course_id}/quizzes` (`Quizzes::QuizzesApiController#create`)
async fn create_action(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
    jsonapi: bool,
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

    // `authorized_action(@context.quizzes.temp_record, @current_user, :create)`
    if !cp.manage_assignments_add {
        return Ok(unauthorized(&call));
    }

    if jsonapi {
        return Err(Fallback("quizzes_api create jsonapi"));
    }
    if qdb::course_has_master_course(pool, course.id).await?
        || qdb::course_is_horizon(pool, course.id).await?
    {
        return Err(Fallback("quizzes_api create master or horizon course"));
    }

    let now = call.ctx.clock.now_naive();
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    if has_gp && qdb::course_has_closed_grading_periods(pool, course.id, now).await? {
        return Err(Fallback("quizzes_api create closed grading periods"));
    }

    let empty_obj = indexmap::IndexMap::new();
    let obj = match call.params.value("quiz") {
        Some(Param::Hash(h)) => h,
        None | Some(Param::Null) => &empty_obj,
        _ => return Err(Fallback("quizzes_api create non-hash quiz param")),
    };

    // Fallback on fields that trigger assignment creation, publish callbacks, HTML sanitization,
    // IP/date validations, or LDB settings.
    for complex_key in [
        "ip_filter",
        "show_correct_answers_at",
        "hide_correct_answers_at",
        "require_lockdown_browser",
        "require_lockdown_browser_for_results",
        "require_lockdown_browser_monitor",
        "lockdown_browser_monitor_data",
    ] {
        if obj.contains_key(complex_key) {
            return Err(Fallback("quizzes_api create complex field"));
        }
    }
    if let Some(p) = obj.get("published") {
        let non_blank = match p {
            Param::Null => false,
            Param::Bool(_) => true,
            _ => p.text().is_some_and(|s| !s.trim().is_empty()),
        };
        if non_blank {
            return Err(Fallback("quizzes_api create published param"));
        }
    }
    if let Some(desc_p) = obj.get("description") {
        if let Some(s) = desc_p.text() {
            if s.contains('<') || s.contains("/files/") || s.contains("$CANVAS_") {
                return Err(Fallback("quizzes_api create html description"));
            }
        }
    }

    // Check explicit quiz_type: if explicitly graded ("assignment" or "graded_survey"),
    // Rails `before_save :build_assignment` runs before `set_defaults` and creates a linked
    // Assignment; fall back so Rails handles assignment creation & callbacks.
    let quiz_type = if let Some(p) = obj.get("quiz_type") {
        match p {
            Param::Null => "assignment".to_string(),
            _ => {
                let s = p.text().unwrap_or("");
                if matches!(s, "assignment" | "graded_survey") {
                    return Err(Fallback("quizzes_api create explicit graded quiz_type"));
                } else if matches!(s, "practice_quiz" | "survey") {
                    s.to_string()
                } else if s.is_empty() {
                    "assignment".to_string()
                } else {
                    return Err(Fallback("quizzes_api create invalid quiz_type"));
                }
            }
        }
    } else {
        "assignment".to_string()
    };

    // Title (validate max 255; blank -> "Unnamed Quiz")
    let title = if let Some(p) = obj.get("title") {
        match p {
            Param::Null => "Unnamed Quiz".to_string(),
            _ => {
                let t = p.text().unwrap_or("");
                if t.chars().count() > 255 {
                    return Err(Fallback("quizzes_api create title validation"));
                }
                if t.trim().is_empty() {
                    "Unnamed Quiz".to_string()
                } else {
                    t.to_string()
                }
            }
        }
    } else {
        "Unnamed Quiz".to_string()
    };

    let description = obj.get("description").and_then(|p| match p {
        Param::Null => None,
        _ => p.text().map(str::to_string),
    });

    // Verify assignment_group_id belongs to course
    let assignment_group_id = if let Some(p) = obj.get("assignment_group_id") {
        match p.text().and_then(|s| s.trim().parse::<i64>().ok()) {
            Some(ag_id) => qdb::find_course_assignment_group_id(pool, course.id, ag_id).await?,
            None => None,
        }
    } else {
        None
    };

    // allowed_attempts (default 1; nil -> -1; < -1 discarded)
    let mut allowed_attempts: i32 = 1;
    if let Some(p) = obj.get("allowed_attempts") {
        let aa = match p {
            Param::Null => Some(-1),
            _ => p.text().and_then(|s| s.trim().parse::<i32>().ok()),
        };
        if let Some(v) = aa {
            if v >= -1 {
                allowed_attempts = v;
            }
        }
    }

    // hide_results ("until_after_last_attempt" only if allowed_attempts > 1)
    let mut hide_results: Option<String> = None;
    if let Some(p) = obj.get("hide_results") {
        match p {
            Param::Null => hide_results = None,
            Param::Hash(_) => return Err(Fallback("quizzes_api create hash hide_results")),
            _ => {
                let s = p.text().unwrap_or("");
                if s.is_empty() {
                    hide_results = None;
                } else if s == "always" {
                    hide_results = Some("always".to_string());
                } else if s == "until_after_last_attempt" {
                    if allowed_attempts > 1 {
                        hide_results = Some("until_after_last_attempt".to_string());
                    }
                } else {
                    return Err(Fallback("quizzes_api create invalid hide_results"));
                }
            }
        }
    }
    let hide_blank = hide_results.as_deref().is_none_or(|s| s.is_empty());

    // show_correct_answers (default true; only valid if hide_results is blank)
    let mut show_correct_answers = true;
    if let Some(p) = obj.get("show_correct_answers") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                show_correct_answers = b;
            }
        }
    }

    // show_correct_answers_last_attempt (default false; only if show_correct_answers && allowed_attempts > 1)
    let mut show_correct_answers_last_attempt = false;
    if let Some(p) = obj.get("show_correct_answers_last_attempt") {
        if show_correct_answers && allowed_attempts > 1 {
            if let Some(b) = param_bool_opt(p) {
                show_correct_answers_last_attempt = b;
            }
        }
    }

    // one_time_results (default false; only if hide_results is blank)
    let mut one_time_results = false;
    if let Some(p) = obj.get("one_time_results") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                one_time_results = b;
            }
        }
    }

    // scoring_policy (default "keep_highest"; only valid if allowed_attempts > 1)
    let mut scoring_policy = "keep_highest".to_string();
    if let Some(p) = obj.get("scoring_policy") {
        if allowed_attempts > 1 {
            if let Some(s) = p.text() {
                if matches!(s, "keep_highest" | "keep_latest" | "keep_average") {
                    scoring_policy = s.to_string();
                } else {
                    return Err(Fallback("quizzes_api create invalid scoring_policy"));
                }
            }
        }
    }

    let one_question_at_a_time = obj
        .get("one_question_at_a_time")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let cant_go_back = if one_question_at_a_time {
        obj.get("cant_go_back")
            .and_then(param_bool_opt)
            .unwrap_or(false)
    } else {
        false
    };
    let shuffle_answers = obj
        .get("shuffle_answers")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let disable_timer_autosubmission = obj
        .get("disable_timer_autosubmission")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let only_visible_to_overrides = obj
        .get("only_visible_to_overrides")
        .and_then(param_bool_opt)
        .unwrap_or(false);
    let anonymous_submissions = obj
        .get("anonymous_submissions")
        .and_then(param_bool_opt)
        .unwrap_or(false);

    let mut time_limit: Option<i32> = None;
    if let Some(p) = obj.get("time_limit") {
        match p {
            Param::Null => time_limit = None,
            _ => {
                let s = p.text().unwrap_or("").trim();
                if !s.is_empty() {
                    if let Ok(v) = s.parse::<i32>() {
                        if v > 0 {
                            time_limit = Some(v);
                        }
                    }
                }
            }
        }
    }

    let access_code = obj.get("access_code").and_then(|p| match p {
        Param::Null => None,
        _ => p.text().filter(|s| !s.is_empty()).map(str::to_string),
    });

    let parse_dt_opt = |key: &str| -> Result<Option<chrono::NaiveDateTime>, Fallback> {
        let Some(p) = obj.get(key) else {
            return Ok(None);
        };
        match p {
            Param::Null => Ok(None),
            _ => {
                let s = p.text().unwrap_or("").trim();
                if s.is_empty() {
                    return Ok(None);
                }
                if !s.contains(':') {
                    return Err(Fallback("quizzes_api create date without time"));
                }
                super::common::parse_iso8601_utc(s)
                    .map(Some)
                    .ok_or(Fallback("quizzes_api create unparseable datetime"))
            }
        }
    };
    let due_at = parse_dt_opt("due_at")?;
    let lock_at = parse_dt_opt("lock_at")?;
    let unlock_at = parse_dt_opt("unlock_at")?;

    let points_possible = if quiz_type == "survey" {
        if let Some(p) = obj.get("points_possible") {
            match p {
                Param::Null => None,
                _ => {
                    let v = p.text().and_then(|s| s.trim().parse::<f64>().ok());
                    if v.is_some_and(|x| x > 2_000_000_000.0) {
                        return Err(Fallback("quizzes_api create points_possible overflow"));
                    }
                    v
                }
            }
        } else {
            None
        }
    } else {
        Some(0.0)
    };

    let quiz = qdb::insert_api_quiz(
        pool,
        course.id,
        course.root_account_id,
        &title,
        description.as_deref(),
        &quiz_type,
        assignment_group_id,
        time_limit,
        disable_timer_autosubmission,
        shuffle_answers,
        hide_results.as_deref(),
        show_correct_answers,
        show_correct_answers_last_attempt,
        None,
        None,
        allowed_attempts,
        &scoring_policy,
        one_question_at_a_time,
        cant_go_back,
        access_code.as_deref(),
        None,
        due_at,
        lock_at,
        unlock_at,
        one_time_results,
        only_visible_to_overrides,
        anonymous_submissions,
        points_possible,
        now,
    )
    .await?;

    let _ = qdb::insert_initial_quiz_version(pool, quiz.id, now).await;

    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp).await?;
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let opts = QuizJsonOpts {
        include_question_types: true,
        jsonapi: false,
        ..QuizJsonOpts::default()
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        None,
        &cp,
        &rights,
        &[],
        &HashMap::new(),
        &[],
        active_sections_count,
        1,
        true,
        false,
        in_paced,
        &opts,
    )
    .await?;
    Ok(call.json(serialized))
}

async fn show_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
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

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };

    // `before_action :check_differentiated_assignments`
    let visible = quiz_visible_to_user(&quiz, &cp, me, &q_ovs, &ov_students, &student_secs)?;
    if me.is_some() && !visible {
        return Ok(unauthorized(&call));
    }

    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp).await?;
    if !rights.read {
        return Ok(unauthorized(&call));
    }

    if let Some(uid) = me {
        let _ = qdb::log_asset_user_access(
            pool,
            uid,
            "Course",
            course.id,
            course.root_account_id,
            &format!("quizzes:quiz_{}", quiz.id),
            "quizzes",
            "quizzes",
            quiz.title.as_deref(),
            call.ctx.clock.now_naive(),
        )
        .await;
    }
    if qdb::course_has_master_course(pool, course.id).await? {
        return Err(Fallback("quizzes_api show master course"));
    }

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpub = !has_subs && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;

    let opts = QuizJsonOpts {
        include_question_types: true,
        jsonapi,
        ..QuizJsonOpts::default()
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpub,
        mod_ids.contains(&quiz.id),
        in_paced,
        &opts,
    )
    .await?;

    let body = if jsonapi {
        json!({ "quizzes": [serialized] })
    } else {
        serialized
    };
    Ok(call.json(body))
}

fn param_bool_opt(p: &Param) -> Option<bool> {
    match p {
        Param::Bool(b) => Some(*b),
        Param::Str(s) | Param::Num(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "t" | "yes" | "on" => Some(true),
            "false" | "0" | "f" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// `PUT /api/v1/courses/{course_id}/quizzes/{id}` (`Quizzes::QuizzesApiController#update`)
async fn update_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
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

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }
    if (has_gp
        && qdb::course_has_closed_grading_periods(pool, course.id, call.ctx.clock.now_naive())
            .await?)
        || qdb::course_has_master_course(pool, course.id).await?
    {
        return Err(Fallback("quizzes_api update grading_periods or master_course"));
    }

    let qparams = if jsonapi {
        match call.params.value("quizzes") {
            Some(Param::List(arr)) => arr.first(),
            other => other,
        }
    } else {
        call.params.value("quiz")
    };
    let Some(Param::Hash(obj)) = qparams else {
        // No quiz params -> no-op save, return current quiz (or fallback if unusual)
        return Err(Fallback("quizzes_api update without quiz hash"));
    };

    // Changes that trigger Assignment sync, publish/unpublish, validation errors, or HTML sanitization -> fallback to Rails.
    for complex_key in [
        "published",
        "due_at",
        "lock_at",
        "unlock_at",
        "assignment_group_id",
        "quiz_type",
        "points_possible",
        "locked",
        "notify_of_update",
        "ip_filter",
        "show_correct_answers_at",
        "hide_correct_answers_at",
        "require_lockdown_browser",
        "require_lockdown_browser_for_results",
        "require_lockdown_browser_monitor",
        "lockdown_browser_monitor_data",
    ] {
        if obj.contains_key(complex_key) {
            return Err(Fallback("quizzes_api update complex or synced field"));
        }
    }
    // If linked to an assignment and changing title/only_visible_to_overrides/allowed_attempts, sync via Rails.
    if quiz.assignment_id.is_some()
        && (obj.contains_key("title")
            || obj.contains_key("only_visible_to_overrides")
            || obj.contains_key("allowed_attempts"))
    {
        return Err(Fallback("quizzes_api update linked assignment field"));
    }
    // If description contains anything needing HTML sanitization / user_content processing, fallback.
    if let Some(desc_p) = obj.get("description") {
        if let Some(s) = desc_p.text() {
            if s.contains('<') || s.contains("/files/") || s.contains("$CANVAS_") {
                return Err(Fallback("quizzes_api update html description"));
            }
        }
    }
    // If time_limit increases while students are taking the quiz, Rails updates open submissions' end_at.
    if obj.contains_key("time_limit") && qdb::quiz_has_student_submissions(pool, quiz.id).await? {
        return Err(Fallback("quizzes_api update time_limit with submissions"));
    }

    if let Some(p) = obj.get("title") {
        match p {
            Param::Null => quiz.title = None,
            _ => {
                let t = p.text().unwrap_or("");
                if t.chars().count() > 255 {
                    return Err(Fallback("quizzes_api update title validation"));
                }
                quiz.title = Some(t.to_string());
            }
        }
    }
    if let Some(p) = obj.get("description") {
        quiz.description = match p {
            Param::Null => None,
            _ => p.text().map(str::to_string),
        };
    }
    if let Some(p) = obj.get("allowed_attempts") {
        let aa = match p {
            Param::Null => Some(-1),
            _ => p.text().and_then(|s| s.trim().parse::<i32>().ok()),
        };
        if let Some(v) = aa {
            if v >= -1 {
                quiz.allowed_attempts = Some(v);
            }
        }
    }
    let eff_attempts = quiz.allowed_attempts.unwrap_or(1);
    if let Some(p) = obj.get("hide_results") {
        match p {
            Param::Null => quiz.hide_results = None,
            Param::Hash(_) => return Err(Fallback("quizzes_api update hash hide_results")),
            _ => {
                let s = p.text().unwrap_or("");
                if s.is_empty() {
                    quiz.hide_results = None;
                } else if s == "always" {
                    quiz.hide_results = Some("always".to_string());
                } else if s == "until_after_last_attempt" {
                    if eff_attempts > 1 {
                        quiz.hide_results = Some("until_after_last_attempt".to_string());
                    }
                } else {
                    return Err(Fallback("quizzes_api update invalid hide_results"));
                }
            }
        }
    }
    let hide_blank = quiz.hide_results.as_deref().is_none_or(|s| s.is_empty());
    if let Some(p) = obj.get("show_correct_answers") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                quiz.show_correct_answers = b;
            }
        }
    }
    if let Some(p) = obj.get("show_correct_answers_last_attempt") {
        if quiz.show_correct_answers && eff_attempts > 1 {
            if let Some(b) = param_bool_opt(p) {
                quiz.show_correct_answers_last_attempt = b;
            }
        }
    }
    if let Some(p) = obj.get("one_time_results") {
        if hide_blank {
            if let Some(b) = param_bool_opt(p) {
                quiz.one_time_results = b;
            }
        }
    }
    if let Some(p) = obj.get("scoring_policy") {
        if eff_attempts > 1 {
            if let Some(s) = p.text() {
                if matches!(s, "keep_highest" | "keep_latest" | "keep_average") {
                    quiz.scoring_policy = Some(s.to_string());
                } else {
                    return Err(Fallback("quizzes_api update invalid scoring_policy"));
                }
            }
        }
    }
    if let Some(p) = obj.get("one_question_at_a_time") {
        if let Some(b) = param_bool_opt(p) {
            quiz.one_question_at_a_time = b;
        }
    }
    if let Some(p) = obj.get("cant_go_back") {
        if quiz.one_question_at_a_time {
            if let Some(b) = param_bool_opt(p) {
                quiz.cant_go_back = b;
            }
        }
    }
    if let Some(p) = obj.get("shuffle_answers") {
        if let Some(b) = param_bool_opt(p) {
            quiz.shuffle_answers = b;
        }
    }
    if let Some(p) = obj.get("time_limit") {
        match p {
            Param::Null => quiz.time_limit = None,
            _ => {
                let s = p.text().unwrap_or("").trim();
                if s.is_empty() {
                    quiz.time_limit = None;
                } else if let Ok(v) = s.parse::<i32>() {
                    if v >= 0 {
                        quiz.time_limit = if v == 0 { None } else { Some(v) };
                    }
                }
            }
        }
    }
    if let Some(p) = obj.get("disable_timer_autosubmission") {
        if let Some(b) = param_bool_opt(p) {
            quiz.disable_timer_autosubmission = b;
        }
    }
    if let Some(p) = obj.get("access_code") {
        quiz.access_code = match p {
            Param::Null => None,
            _ => p.text().filter(|s| !s.is_empty()).map(str::to_string),
        };
    }
    if let Some(p) = obj.get("only_visible_to_overrides") {
        if let Some(b) = param_bool_opt(p) {
            quiz.only_visible_to_overrides = b;
        }
    }
    if let Some(p) = obj.get("anonymous_submissions") {
        if let Some(b) = param_bool_opt(p) {
            quiz.anonymous_submissions = b;
        }
    }
    if let Some(p) = obj.get("require_lockdown_browser") {
        if let Some(b) = param_bool_opt(p) {
            quiz.require_lockdown_browser = b;
        }
    }
    if let Some(p) = obj.get("require_lockdown_browser_for_results") {
        if let Some(b) = param_bool_opt(p) {
            quiz.require_lockdown_browser_for_results = b;
        }
    }
    if let Some(p) = obj.get("require_lockdown_browser_monitor") {
        if let Some(b) = param_bool_opt(p) {
            quiz.require_lockdown_browser_monitor = b;
        }
    }
    if let Some(p) = obj.get("lockdown_browser_monitor_data") {
        quiz.lockdown_browser_monitor_data = match p {
            Param::Null => None,
            _ => p.text().map(str::to_string),
        };
    }

    let now = call.ctx.clock.now_naive();
    qdb::update_quiz_simple_fields(
        pool,
        quiz.id,
        quiz.title.as_deref(),
        quiz.description.as_deref(),
        quiz.time_limit,
        quiz.disable_timer_autosubmission,
        quiz.shuffle_answers,
        quiz.hide_results.as_deref(),
        quiz.show_correct_answers,
        quiz.show_correct_answers_last_attempt,
        quiz.show_correct_answers_at,
        quiz.hide_correct_answers_at,
        quiz.allowed_attempts,
        quiz.scoring_policy.as_deref(),
        quiz.one_question_at_a_time,
        quiz.cant_go_back,
        quiz.access_code.as_deref(),
        quiz.ip_filter.as_deref(),
        quiz.one_time_results,
        quiz.only_visible_to_overrides,
        quiz.anonymous_submissions,
        quiz.require_lockdown_browser,
        quiz.require_lockdown_browser_for_results,
        quiz.require_lockdown_browser_monitor,
        quiz.lockdown_browser_monitor_data.as_deref(),
        now,
    )
    .await?;
    quiz.updated_at = now;

    if jsonapi {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpub = !has_subs && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;

    let opts = QuizJsonOpts {
        include_question_types: true,
        jsonapi: false,
        ..QuizJsonOpts::default()
    };
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpub,
        mod_ids.contains(&quiz.id),
        in_paced,
        &opts,
    )
    .await?;
    Ok(call.json(serialized))
}

async fn destroy_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
    jsonapi: bool,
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

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(mut quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp).await?;

    if !rights.delete {
        return Ok(unauthorized(&call));
    }

    // If linked to an assignment, master course, or modules, let Rails handle cascading destroy callbacks
    if quiz.assignment_id.is_some() {
        return Err(Fallback("quizzes_api destroy with linked assignment"));
    }
    if qdb::course_has_master_course(pool, course.id).await? {
        return Err(Fallback("quizzes_api destroy master course"));
    }
    let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
    if mod_ids.contains(&quiz.id) {
        return Err(Fallback("quizzes_api destroy module item"));
    }

    let now = call.ctx.clock.now_naive();
    qdb::soft_delete_quiz(pool, quiz.id, now).await?;
    quiz.workflow_state = "deleted".into();
    quiz.deleted_at = Some(now);
    quiz.updated_at = now;

    if jsonapi {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let serialized = serialize_quiz_json(
        &call,
        pool,
        &course,
        &quiz,
        None,
        &cp,
        &rights,
        &[],
        &HashMap::new(),
        &[],
        active_sections_count,
        ver,
        !has_subs,
        false,
        in_paced,
        &QuizJsonOpts::default(),
    )
    .await?;
    Ok(call.json(serialized))
}

/// `POST /api/v1/courses/{course_id}/quizzes/{id}/reorder` (`Quizzes::QuizSortables#reorder!`)
async fn reorder_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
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

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let order_items = parse_reorder_items(&call)?;
    let existing_qs = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let existing_gs = qdb::list_quiz_groups(pool, quiz.id).await?;

    let mut q_updates: Vec<(i64, i32)> = Vec::new();
    let mut g_updates: Vec<(i64, i32)> = Vec::new();
    let mut pos: i32 = 0;

    for (kind, id) in order_items {
        match kind.as_str() {
            "question" => {
                if existing_qs.iter().any(|q| q.id == id) {
                    pos += 1;
                    q_updates.push((id, pos));
                }
            }
            "group" => {
                if existing_gs.iter().any(|g| g.id == id) {
                    pos += 1;
                    g_updates.push((id, pos));
                }
            }
            _ => {}
        }
    }

    qdb::update_quiz_question_positions(pool, &q_updates, None).await?;
    qdb::update_quiz_group_positions(pool, &g_updates).await?;
    qdb::mark_quiz_edited(pool, quiz.id, call.ctx.clock.now_naive()).await?;

    Ok(StatusCode::NO_CONTENT.into_response())
}

pub fn parse_reorder_items(call: &Call) -> Result<Vec<(String, i64)>, Fallback> {
    let Some(Param::List(items)) = call.params.value("order") else {
        return Err(Fallback("reorder missing order array"));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Param::Hash(obj) = item else {
            return Err(Fallback("reorder item not object"));
        };
        let kind = obj
            .get("type")
            .and_then(Param::text)
            .unwrap_or("")
            .to_string();
        let id = obj
            .get("id")
            .and_then(Param::text)
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0);
        out.push((kind, id));
    }
    Ok(out)
}

/// `POST /api/v1/courses/{course_id}/quizzes/{id}/validate_access_code`
async fn validate_access_code_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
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

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(&quiz, &cp, me, &q_ovs, &ov_students, &student_secs)?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp).await?;

    if !rights.read {
        return Ok(unauthorized(&call));
    }

    let correct = match quiz.access_code.as_deref() {
        Some(code) if !code.trim().is_empty() => call.params.get("access_code") == Some(code),
        _ => false,
    };
    Ok(call.json(Value::Bool(correct)))
}

/// `GET /api/v1/courses/{course_id}/quizzes/{quiz_id}/ip_filters`
async fn ip_filters_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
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

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let mut filters: Vec<Value> = Vec::new();
    if let Some(ipf) = quiz.ip_filter.as_deref().filter(|s| !s.trim().is_empty()) {
        filters.push(json!({
            "name": "Current Filter",
            "account": quiz.title,
            "filter": ipf,
        }));
    }

    let chain = qdb::account_chain_for_ip_filters(pool, course.account_id).await?;
    for acct in chain {
        let Some(raw_settings) = acct.settings.as_deref().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let y = yaml::decode(raw_settings).map_err(|_| Fallback("account settings YAML decode"))?;
        let Some(ip_map) = y.get("ip_filters").and_then(YamlValue::as_hash) else {
            continue;
        };
        let mut pairs: Vec<(String, Value)> = Vec::new();
        for (k, v) in ip_map {
            let key = match k {
                YamlValue::Str(s) | YamlValue::Symbol(s) => s.clone(),
                _ => continue,
            };
            pairs.push((key, super::common::yaml_to_json(v)));
        }
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        for (k, v) in pairs {
            filters.push(json!({
                "name": k,
                "account": acct.name,
                "filter": v,
            }));
        }
    }

    let Some(page) = Page::from_params(&call.params, filters.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&filters).to_vec();
    let base_url = format!(
        "{}/api/v1/courses/{}/quizzes/{}/ip_filters",
        call.origin, course.id, quiz.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(
        call.json(json!({ "quiz_ip_filters": slice })),
        &link,
    ))
}
