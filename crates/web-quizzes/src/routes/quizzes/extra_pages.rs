//! Additional Classic Quiz routes:
//! - `POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files`
//!   (`Quizzes::QuizSubmissionFilesController#create`)
//! - `GET  /courses/{course_id}/quizzes/{quiz_id}/statistics`
//!   (`Quizzes::QuizzesController#statistics` — React `quiz_statistics` page)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
use serde_json::{Map, Value, json};

use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found, quiz_unauthorized};
use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, unauthorized,
};
use super::common::{
    eval_course_perms, eval_quiz_rights, load_course_perm, load_observer_context, parse_id,
    quiz_visible_to_user,
};
use super::show_page::course_perms_from_shell;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::file_store::{self, LocalStore, PreflightOpts};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

const EXTRA_PAGE_RIGHTS: &[&'static str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_course_content_edit",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_grades",
    "view_all_grades",
    "participate_as_student",
    "view_quiz_answer_audits",
    "read_sis",
    "manage_sis",
];

// ============================================================================
// POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files
// ============================================================================

pub async fn submission_files_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        submission_files_create_action(call, course_id, quiz_id, lang)
    })
    .await
}

async fn submission_files_create_action(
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
    if quiz.is_deleted() {
        return Ok(call.error(ApiError::NotFound));
    }

    let Some(me) = call.ctx.login.as_ref().map(|l| l.user.id) else {
        return Ok(unauthorized(&call));
    };
    let Some(qs) = qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, Some(me)).await?;
    load_observer_context(pool, course.id, Some(me), &mut cp).await?;

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let rights =
        eval_quiz_rights(pool, &course, &quiz, &cp, Some(me), visible, has_gp, now).await?;

    if !rights.submit {
        return Ok(unauthorized(&call));
    }

    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let opts = PreflightOpts {
        context_type: "Quizzes::QuizSubmission",
        context_id: qs.id,
        root_account_id: quiz.root_account_id.unwrap_or(course.root_account_id),
        user_id: Some(me),
        default_folder_id: None,
        check_quota: false,
        temporary: false,
        file_param: Some("file"),
        usage_rights_required: false,
    };
    let outcome = file_store::preflight(&call, &store, &opts, None).await?;
    if outcome.response.status() != StatusCode::OK {
        return Ok(outcome.response);
    }

    // Wrap in `{ "attachments": [ ... ] }` matching `api_attachment_preflight_json`.
    let Ok(body_bytes) = axum::body::to_bytes(outcome.response.into_body(), 1024 * 1024).await else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };
    let Ok(inner) = serde_json::from_slice::<Value>(&body_bytes) else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };
    Ok(call.json(json!({ "attachments": [inner] })))
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{quiz_id}/statistics
// ============================================================================

pub async fn quizzes_statistics_page(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        quizzes_statistics_page_inner(req, course, id, headers)
    })
    .await
}

async fn quizzes_statistics_page_inner(
    req: Req,
    raw_course: String,
    raw_quiz: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#statistics non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, EXTRA_PAGE_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
    };
    let me = shell.user.id;
    let cp =
        course_perms_from_shell(pool, &ctx, course_id, course_env.is_public.unwrap_or(false), me)
            .await?;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let now = req.ctx.clock.now_naive();
    let rights =
        eval_quiz_rights(pool, &course_row, &quiz, &cp, Some(me), true, has_gp, now).await?;
    if !rights.read_statistics {
        // `set_download_submission_dialog_title` ran first
        let mut env = Map::new();
        env.insert("SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(), json!("Download All Quiz File Upload Submissions"));
        return quiz_unauthorized(&req, &shell, ctx, &headers, course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default()), env).await;
    }

    let title = quiz.title.clone().unwrap_or_default();
    let origin = &shell.base_url;
    let mut env = serde_json::Map::new();
    env.insert(
        "SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(),
        Value::String("Download All Quiz File Upload Submissions".into()),
    );
    env.insert(
        "quiz_url".into(),
        Value::String(format!(
            "{origin}/api/v1/courses/{course_id}/quizzes/{}",
            quiz.id
        )),
    );
    env.insert(
        "quiz_statistics_url".into(),
        Value::String(format!(
            "{origin}/api/v1/courses/{course_id}/quizzes/{}/statistics",
            quiz.id
        )),
    );
    env.insert(
        "course_sections_url".into(),
        Value::String(format!("{origin}/api/v1/courses/{course_id}/sections")),
    );
    env.insert(
        "quiz_reports_url".into(),
        Value::String(format!(
            "{origin}/api/v1/courses/{course_id}/quizzes/{}/reports",
            quiz.id
        )),
    );

    let quiz_path = format!("/courses/{course_id}/quizzes/{}", quiz.id);
    let page = ctx.page(Page {
        title: Some(format!("{title}: Statistics")),
        js_bundles: vec!["quiz_statistics"],
        css_bundles: vec!["quizzes", "canvas_quizzes"],
        env,
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(title, quiz_path.clone()),
            Crumb::link("Statistics", format!("{quiz_path}/statistics")),
        ],
        active_tab: Some("quizzes".into()),
        context_in_env: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{quiz_id}/moderate (`quizzes#moderate`)
// ============================================================================

pub async fn quizzes_moderate(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let accept = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_json = accept.contains("application/json")
        || accept.contains("+json")
        || (!accept.contains("text/html")
            && req
                .headers()
                .get("x-requested-with")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest")));
    if is_json {
        let lang = accept_language(&req);
        api::serve(app, req, move |call| {
            quizzes_moderate_json_action(call, course_id, quiz_id, lang)
        })
        .await
    } else {
        let headers = req.headers().clone();
        crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
            quizzes_moderate_html_inner(req, course_id, quiz_id, headers)
        })
        .await
    }
}

async fn quizzes_moderate_json_action(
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
    if !cp.manage_grades {
        return Ok(unauthorized(&call));
    }
    let limited_secs =
        super::stats_reports_api::caller_limited_sections(pool, course.id, &cp, me).await?;
    let mut students =
        qdb::course_students_ordered_with_inactive(pool, course.id, limited_secs.as_deref())
            .await?;
    if let Some(term) = call
        .params
        .get("search_term")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let needle = term.to_lowercase();
        let urows = canvas_db::serializer_rows::users(pool, &students).await?;
        let keep: std::collections::HashSet<i64> = urows
            .iter()
            .filter(|u| {
                u.name.as_deref().is_some_and(|n| n.to_lowercase().contains(&needle))
                    || u.sortable_name.as_deref().is_some_and(|n| n.to_lowercase().contains(&needle))
                    || u.short_name.as_deref().is_some_and(|n| n.to_lowercase().contains(&needle))
            })
            .map(|u| u.id)
            .collect();
        students.retain(|id| keep.contains(id));
    }
    let now = call.ctx.clock.now_naive();
    let last_updated_at = match call
        .params
        .get("last_updated_at")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let zone = crate::time_parse::request_zone(&call.ctx).await?;
            crate::time_parse::ar_cast(&zone, raw, now)
        }
        None => None,
    };
    let page_num = call
        .params
        .get("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let offset = (page_num - 1) * 50;
    let total_students = students.len();
    let total_pages = total_students.max(1).div_ceil(50);
    let uids: Vec<i64> = students.into_iter().skip(offset).take(50).collect();
    let mut subs = qdb::list_quiz_submissions_for_users(pool, quiz.id, &uids).await?;
    if let Some(cutoff) = last_updated_at {
        subs.retain(|s| s.updated_at > cutoff);
    }
    let mut out = Vec::with_capacity(subs.len());
    for sub in &subs {
        let mut obj = super::classic_writes::serialize_qs_extension_json(&quiz, sub, now)?;
        if let Value::Object(ref mut m) = obj {
            m.remove("submission_data");
            m.remove("quiz_data");
        }
        out.push(obj);
    }
    let base_url = format!("{}/courses/{}/quizzes/{}/moderate", call.origin, course.id, quiz.id);
    let mut links = vec![format!("<{base_url}?page={page_num}&per_page=50>; rel=\"current\"")];
    if page_num < total_pages {
        links.push(format!("<{base_url}?page={}&per_page=50>; rel=\"next\"", page_num + 1));
    }
    if page_num > 1 {
        links.push(format!("<{base_url}?page={}&per_page=50>; rel=\"prev\"", page_num - 1));
    }
    links.push(format!("<{base_url}?page=1&per_page=50>; rel=\"first\""));
    links.push(format!("<{base_url}?page={total_pages}&per_page=50>; rel=\"last\""));
    let mut resp = call.json(Value::Array(out));
    if let Ok(hv) = axum::http::HeaderValue::from_str(&links.join(",")) {
        resp.headers_mut().insert(axum::http::header::LINK, hv);
    }
    Ok(resp)
}

async fn quizzes_moderate_html_inner(
    req: Req,
    raw_course_id: String,
    raw_quiz_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use super::show_page::{html_escape, masked_csrf_token, render_score};

    crate::api::format::segment(&raw_course_id)?;
    crate::api::format::segment(&raw_quiz_id)?;
    let Some(course_id) = find_active_course(&req, &raw_course_id, "quizzes#moderate non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz_id)?;

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, EXTRA_PAGE_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
    };
    let me = shell.user.id;
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let cp = course_perms_from_shell(
        pool,
        &ctx,
        course_id,
        course_env.is_public.unwrap_or(false),
        me,
    )
    .await?;
    if !cp.manage_grades {
        return quiz_unauthorized(&req, &shell, ctx, &headers, course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default()), Map::new()).await;
    }
    let limited_secs =
        super::stats_reports_api::caller_limited_sections(pool, course_id, &cp, Some(me)).await?;
    let mut uids =
        qdb::course_students_ordered_with_inactive(pool, course_id, limited_secs.as_deref())
            .await?;
    let user_rows_all = canvas_db::serializer_rows::users(pool, &uids).await?;
    if let Some(term) = req
        .params
        .get("search_term")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let needle = term.to_lowercase();
        let keep: std::collections::HashSet<i64> = user_rows_all
            .iter()
            .filter(|u| {
                u.name.as_deref().is_some_and(|n| n.to_lowercase().contains(&needle))
                    || u.sortable_name.as_deref().is_some_and(|n| n.to_lowercase().contains(&needle))
                    || u.short_name.as_deref().is_some_and(|n| n.to_lowercase().contains(&needle))
            })
            .map(|u| u.id)
            .collect();
        uids.retain(|id| keep.contains(id));
    }
    let pg = api::paginate::Page::from_params(&req.params, uids.len())
        .map(|p| api::paginate::Page { per_page: 50, ..p })
        .filter(|p| p.current <= p.last())
        .ok_or_else(|| Fallback::not_found_at(page::error_pages::ErrorAt::new("Course", course_id, Some("quizzes"))))?;
    let offset = pg.range().start;
    let uids = pg.slice(&uids);
    let defaults = [("context_id", course_id.to_string()), ("context_type", "Course".to_string())];
    let pagination = page::will_paginate::render(
        pg.current as i64,
        pg.last() as i64,
        |p| page::will_paginate::href(&req.path, &req.params, &defaults, p),
        None,
    );
    let users_by_id: HashMap<i64, &canvas_db::serializer_rows::User> =
        user_rows_all.iter().map(|u| (u.id, u)).collect();
    let mut subs = qdb::list_quiz_submissions_for_users(pool, quiz.id, uids).await?;
    let now = req.ctx.clock.now_naive();
    if let Some(raw) = req
        .params
        .get("last_updated_at")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let zone = crate::time_parse::request_zone(&req.ctx).await?;
        if let Some(cutoff) = crate::time_parse::ar_cast(&zone, raw, now) {
            subs.retain(|s| s.updated_at > cutoff);
        }
    }
    let subs_by_uid: HashMap<i64, &qdb::QuizSubmissionRow> =
        subs.iter().filter_map(|s| s.user_id.map(|u| (u, s))).collect();
    let qid = quiz.id;
    let title = quiz.title.as_deref().unwrap_or("Unnamed Quiz");
    let allowed = quiz.allowed_attempts.unwrap_or(1);
    let can_add_cls = if allowed < 0 { "can_add_attempts" } else { "" };
    let att_left_hide = if allowed < 0 { "display: none;" } else { "" };
    let search_value = req.params.get("search_term")
        .map(|term| format!(r#" value="{}""#, html_escape(term))).unwrap_or_default();
    let csrf = if req.ctx.csrf.protect {
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#,
            html_escape(&masked_csrf_token(&req)))
    } else {
        String::new()
    };

    let mut body = String::with_capacity(8192);
    let _ = write!(
        body,
        "<div class=\"alert\" id=\"outstanding_quiz_submissions_found\" style=\"display: none\">\n\
           There are outstanding quiz submissions.\n\
           <a href=\"#\" role=\"button\" class=\"icon-not-graded outstanding_link\" id=\"check_outstanding\">Check on outstanding quiz submissions</a>\n\
         </div>\n\
         <div class=\"moderate_header\">\n\
           <h1>Moderate Quiz</h1>\n\
         </div>\n\
         <form action=\"/courses/{course_id}/quizzes/{qid}/moderate\" accept-charset=\"UTF-8\" method=\"get\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\n\
           <div class=\"ic-Form-control\">\n\
             <div class=\"ic-Input-group\">\n\
               <input type=\"text\" name=\"search_term\" id=\"search_term\"{search_value} class=\"ic-Input\" placeholder=\"Search People\" aria_label=\"Search people. As you type in this field, the list of people will be automatically filtered to only include those whose names match your input.\" />\n\
               <input type=\"submit\" name=\"commit\" value=\"Filter\" class=\"Button\" data-disable-with=\"Filter\" />\n\
             </div>\n\
           </div>\n\
         </form>\n\
         <table id=\"students\" class=\"ic-Table ic-Table--striped {can_add_cls}\">\n\
           <thead>\n\
             <tr>\n\
               <th scope=\"col\" class=\"check\"><input type=\"checkbox\" id=\"check_all\" title=\"Select/Deselect All\"/></th>\n\
               <th scope=\"col\" class=\"name\">Student</th>\n\
               <th scope=\"col\">Attempt</th>\n\
               <th scope=\"col\">Time</th>\n\
               <th scope=\"col\" style=\"{att_left_hide}\">Attempts Left</th>\n\
               <th scope='col'>Score</th>\n\
               <th scope=\"col\" class=\"unlocked_col\"><span class=\"screenreader-only\">Manually Unlocked</span>&nbsp;</th>\n\
               <th scope=\"col\" class=\"edit\"><a href=\"#\" class=\"reload_link\" role=\"button\"><img alt=\"Reload student table\" src=\"{img_ajax_reload}\" /></a></th>\n\
             </tr>\n\
           </thead>\n\
           <tbody>\n",
        img_ajax_reload = super::show_page::image_url("ajax-reload.gif"),
    );

    let anon = quiz.is_survey() && quiz.anonymous_submissions;
    for (idx, &stu_id) in uids.iter().enumerate() {
        let sub = subs_by_uid.get(&stu_id).copied();
        let stu_user = users_by_id.get(&stu_id).copied();
        let stu_name = if anon {
            format!("Student {}", offset + idx + 1)
        } else {
            stu_user
                .and_then(|u| u.sortable_name.as_deref().filter(|s| !s.is_empty()).or(u.name.as_deref()))
                .unwrap_or("")
                .to_string()
        };
        let stu_esc = html_escape(&stu_name);
        let extendable = sub.is_some_and(|s| {
            s.workflow_state == "untaken"
                && quiz.time_limit.is_some()
                && s.end_at
                    .is_some_and(|e| e + chrono::TimeDelta::hours(1) > now)
        });
        let in_prog = sub.is_some_and(|s| s.workflow_state == "untaken");
        let man_unl = sub.is_some_and(|s| s.manually_unlocked.unwrap_or(false));
        let started_attr = sub
            .and_then(|s| s.started_at)
            .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
            .unwrap_or_default();
        let end_attr = sub
            .and_then(|s| s.end_at)
            .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
            .unwrap_or_default();
        let extra_time = sub.and_then(|s| s.extra_time).unwrap_or(0);
        let extra_time_hide = if extra_time == 0 { "display: none;" } else { "" };
        let extra_time_txt = if extra_time == 1 {
            "gets 1 extra minute on each attempt".to_string()
        } else {
            format!("gets {extra_time} extra minutes on each attempt")
        };
        let name_html = if let Some(s) = sub {
            format!(
                "<a class=\"student_name\" href=\"/courses/{course_id}/quizzes/{qid}/history?quiz_submission_id={}\">{stu_esc}</a>",
                s.id
            )
        } else {
            stu_esc.clone()
        };
        let attempt_txt = match sub {
            Some(s) if !s.is_settings_only() => s.attempt.unwrap_or(0).to_string(),
            _ => "--".to_string(),
        };
        let time_txt = match sub {
            Some(s) if !s.is_settings_only() => {
                if s.is_completed() {
                    let secs = match (s.started_at, s.finished_at) {
                        (Some(st), Some(fi)) => (fi - st).num_seconds().abs(),
                        _ => 0,
                    };
                    let mins = (secs + 30) / 60;
                    let w = match mins {
                        0 => "less than a minute".to_string(),
                        1 => "1 minute".to_string(),
                        2..=44 => format!("{mins} minutes"),
                        45..=89 => "about 1 hour".to_string(),
                        _ => format!("about {} hours", (mins + 30) / 60),
                    };
                    format!("finished in {w}")
                } else if s.end_at.is_some_and(|e| e <= now) {
                    "--".to_string()
                } else {
                    "in progress".to_string()
                }
            }
            _ => String::new(),
        };
        let att_left_txt = if allowed < 0 {
            "--".to_string()
        } else if let Some(s) = sub {
            (allowed - s.attempt.unwrap_or(0) + s.extra_attempts.unwrap_or(0))
                .max(0)
                .to_string()
        } else {
            allowed.to_string()
        };
        let score_txt = sub
            .and_then(|s| s.kept_score)
            .map(|sc| render_score(Some(sc)))
            .unwrap_or_default();
        let unl_hide = if man_unl { "" } else { "display: none;" };
        let extra_att_txt = sub
            .and_then(|s| s.extra_attempts)
            .map(|n| n.to_string())
            .unwrap_or_default();

        let _ = write!(
            body,
            "<tr class=\"student {} {} {}\" id=\"student_{}\" data-started-at=\"{started_attr}\" data-end-at=\"{end_attr}\" data-user-id=\"{}\">\n\
               <td class=\"check\"><input type=\"checkbox\" class=\"student_check\" data-id=\"{}\" title=\"Select {stu_esc}\"/></td>\n\
               <td class=\"name\">{name_html} <div class='extra_time_allowed' style=\"{extra_time_hide}\">{extra_time_txt}</div></td>\n\
               <td class=\"attempt number\">{attempt_txt}</td>\n\
               <td class=\"time_holder\"><span class=\"time\">{time_txt}</span> <a href=\"#\" class=\"extend_time_link no-hover\"><img alt=\"Add Time\" src=\"{img_history}\" /></a></td>\n\
               <td class=\"attempts_left number\" style=\"{att_left_hide}\">{att_left_txt}</td>\n\
               <td class=\"score_holder\"><span class=\"score\">{score_txt}</span></td>\n\
               <td class=\"unlocked_col\"><span class=\"unlocked\" title=\"Manually Unlocked\" style=\"{unl_hide}\"><i class=\"icon-unlock standalone-icon\" alt=\"Manually Unlocked\"><span class=\"screenreader-only\">Manually Unlocked</span></i></span></td>\n\
               <td class=\"edit links\"><span class=\"extra_attempts\" style=\"display: none;\">{extra_att_txt}</span><a href=\"#\" class=\"moderate_student_link no-hover\" title=\"Change user extensions\"><i class=\"icon-edit standalone-icon\"><span class=\"screenreader-only\">Change user extensions</span></i></a></td>\n\
             </tr>\n",
            if extendable { "extendable" } else { "" },
            if in_prog { "in_progress" } else { "" },
            if man_unl { "manually_unlocked" } else { "" },
            stu_id,
            stu_id,
            stu_id,
        img_history = super::show_page::image_url("history.png"),
    );
    }

    body.push_str("  </tbody>\n</table>\n");
    body.push_str(&pagination);
    body.push_str(
        "\
         <a href=\"#\" class=\"icon-edit moderate_multiple_link\" role=\"button\" style=\"display: none;\">Change Extensions for <span id=\"checked_count\">X</span> Selected Students</a>\n\
         <div id=\"extend_time_dialog\" class=\"student_extension_dialog\" style=\"display: none;\">\n\
           <p>You can give this student extra time on their current quiz attempt. How much time would you like to give them?</p>\n\
           <dl class=\"clearfix\"><dt>Started:</dt><dd class=\"started_at\"></dd><dt>Ending:</dt><dd class=\"end_at\"></dd></dl>\n\
           <div class=\"relative_time\">\n\
             <label for=\"extend_quiz_mins\">End the quiz</label>\n\
             <input type=\"text\" name=\"time\" title=\"minutes to add\" />\n\
             <label for=\"extend_from_time\">minutes from</label>\n\
             <select name=\"time_type\"><option value=\"extend_from_now\">now</option><option value=\"extend_from_end_at\">the current end time</option></select>\n\
             <p class=\"note\">Maximum of 1440 minutes (24 hours)</p>\n\
           </div>\n\
           <div class=\"button-container\">\n\
             <button type=\"button\" class=\"btn cancel_button\">Cancel</button>\n\
             <button type=\"button\" class=\"btn btn-primary save_button\">Extend Time</button>\n\
           </div>\n\
         </div>\n\
         <div id=\"moderate_student_dialog\" class=\"student_extension_dialog\" style=\"display: none;\">\n\
           <h2>Student Extensions</h2>\n",
    );
    let _ = write!(
        body,
        "  <form id=\"moderate_student_form\" action=\"\" accept-charset=\"UTF-8\" method=\"post\">\n\
             <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}\n"
    );
    if allowed > 0 {
        let _ = write!(
            body,
            "    <div class=\"field extra_attempts\">\n\
                   <label for=\"extension_extra_attempts\">Extra Attempts: <em class=\"note\">everyone already gets {allowed}</em></label>\n\
                   <span class=\"input\"><input id=\"extension_extra_attempts\" type=\"text\" name=\"extra_attempts\" title=\"additional extra attempts\"/> <span class=\"units\">attempts</span></span>\n\
                 </div>\n"
        );
    }
    if let Some(tl) = quiz.time_limit {
        let _ = write!(
            body,
            "    <div class=\"field extra_time\">\n\
                   <label for=\"extra_time\">Extra time on every attempt: <em class=\"note\">everyone already gets {tl} minutes</em></label>\n\
                   <span class=\"input\"><input id=\"extension_extra_time\" type=\"text\" name=\"extra_time\" title=\"additional minutes on each attempt\"/> <span class=\"units\">minutes</span></span>\n\
                 </div>\n\
                 <div class=\"field cutoff_warning\"><span class=\"cutoff_warning\"><p class=\"note\">Quiz attempts whose availability dates have passed will still auto-submit even if the extended time has not expired.</p></span></div>\n"
        );
    }
    if quiz.one_time_results {
        body.push_str(
            "    <div class=\"field one_time_results\">\n\
                   <input type=\"hidden\" name=\"reset_has_seen_results\" value=\"0\"/>\n\
                   <input type=\"checkbox\" name=\"reset_has_seen_results\" id=\"extension_reset_has_seen_results\" value=\"1\" />\n\
                   <label for=\"extension_reset_has_seen_results\">Let the student see the results one more time</label>\n\
                 </div>\n",
        );
    }
    let last_upd = subs
        .iter()
        .map(|s| s.updated_at)
        .max()
        .map(|t| (t - chrono::TimeDelta::minutes(5)).format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default();
    let update_page = req.params.get("page")
        .map(|p| format!("&amp;page={}", canvas_core::cookie::rack_escape(p)))
        .unwrap_or_default();
    let now_str = now.format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let _ = write!(
        body,
        "    <div class=\"field manually_unlock\">\n\
               <input type=\"hidden\" aria-hidden='true' name=\"manually_unlocked\" value=\"0\"/>\n\
               <input type=\"checkbox\" name=\"manually_unlocked\" id=\"extension_manually_unlocked\" value=\"1\"/>\n\
               <label for=\"extension_manually_unlocked\">Manually unlock the quiz for the next attempt</label>\n\
             </div>\n\
             <div class=\"button-container\">\n\
               <button type=\"button\" class=\"btn dialog_closer cancel_button\">Cancel</button>\n\
               <button type=\"submit\" class=\"btn btn-primary save_button\">Save</button>\n\
             </div>\n\
           </form>\n\
         </div>\n\
         <div class=\"student-extension-dialog\" id=\"autosubmit_form\" tabindex=\"0\" style=\"display: none;\">\n\
           <div id=\"autosubmit_content_description_things_to_do\" style=\"display: none\">These quiz submissions are outstanding, likely because a student left the quiz page prior to submission.  If you would like to grade them, please press &#39;Submit&#39; below. </div>\n\
           <div id=\"autosubmit_content\" class=\"autosubmit_form_dialog_content with-scrolling-right-side\"><div class='child_container'><dl class=\"outstanding_submissions_list\"><dt class=\"example_autosubmit_row autosubmit_data_row\" style=\"display: none;\"><input type=\"checkbox\" name=\"quiz_submission_ids[]\" class=\"autosubmit_selection_checkbox\" value=\"\"/><label for=\"student_selection\">student_name</label></dt></dl></div></div>\n\
           <div class=\"button-container autosubmit_form_controls\">\n\
             <button type=\"button\" id=\"autosubmit_form_cancel_btn\" class=\"btn dialog_closer cancel_button\">Cancel</button>\n\
             <button id=\"autosubmit_form_submit_btn\" class=\"btn btn-primary submit-btn\" data-text-while-loading='Submitting...' type=\"submit\" disabled>Submit</button>\n\
           </div>\n\
         </div>\n\
         <div style=\"display: none;\">\n\
           <span class=\"now\">{now_str}</span>\n\
           <a href=\"/courses/{course_id}/quizzes/{qid}/moderate?last_updated_at=%7B%7B+update+%7D%7D{update_page}\" class=\"update_url\">&nbsp;</span>\n\
           <span class=\"last_updated_at\">{last_upd}</span>\n\
           <a href=\"/courses/{course_id}/quizzes/{qid}/extensions/%7B%7B%20user_id%20%7D%7D\" class=\"extension_url\">&nbsp;</a>\n\
           <a href=\"/api/v1/courses/{course_id}/quizzes/{qid}/outstanding_quiz_submissions\" class=\"outstanding_index_url\">&nbsp;</a>\n\
           <a href=\"/api/v1/courses/{course_id}/quizzes/{qid}/outstanding_quiz_submissions\" class=\"outstanding_grade_url\">&nbsp;</a>\n\
         </div>\n"
    );

    let quiz_path = format!("/courses/{course_id}/quizzes/{qid}");
    let page = ctx.page(Page {
        title: Some(format!("{title}: Moderate")),
        js_bundles: vec!["moderate_quiz"],
        css_bundles: vec!["moderate_quiz"],
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(title.to_string(), quiz_path),
            Crumb::text("Moderate Quiz"),
        ],
        active_tab: Some("quizzes".into()),
        context_in_env: true,
        js_env_from_view: true,
        content: body,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
