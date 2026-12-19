//! Remaining Classic Quiz web routes:
//! - `GET /courses/{course_id}/quizzes/{quiz_id}/lockdown_browser_required`
//! - `GET /courses/{course_id}/quizzes/{quiz_id}/read_only`
//! - `GET /courses/{course_id}/quizzes/{quiz_id}/submission_html`
//! - `GET /courses/{course_id}/quizzes/{quiz_id}/submissions` (`quiz_submissions#index`)

use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store as qdb;
use serde_json::{Map, Value, json};

use super::common::{eval_quiz_rights, quiz_visible_to_user};
use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found, quiz_unauthorized};
use super::history_page::{
    render_quiz_submission_results_html, results_visible_for_user, show_correct_answers_for_user,
};
use super::show_page::{course_perms_from_shell, html_escape, masked_csrf_token, quiz_display_title};
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

const TAIL_RIGHTS: &[&'static str] = &[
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
    "read_question_banks",
];

// ---------------------------------------------------------------------------
// 1. `GET /courses/{course_id}/quizzes/{quiz_id}/lockdown_browser_required`
// ---------------------------------------------------------------------------

pub async fn lockdown_browser_required(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| lockdown_browser_required_page(r, course_id, quiz_id, headers)).await
}

async fn lockdown_browser_required_page(
    req: Req,
    raw_course: String,
    raw_quiz: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    // the action never reads `:quiz_id`, but the router's constraint does
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    // `require_context`: `api_find(Course.active, params[:course_id])`
    let found = match crate::api::find::course_id_in(&req.ctx, &raw_course).await? {
        Some(id) => canvas_db::nav_tabs::course(req.ctx.app.db.default_pool(), id).await?,
        None => None,
    };
    let Some(course_id) = found.filter(|c| c.workflow_state != "deleted").map(|c| c.id) else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, TAIL_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();

    let download_url: Option<String> = canvas_db::settings::plugin_setting(pool, "lockdown_browser")
        .await
        .ok()
        .flatten()
        .and_then(|(raw_settings, disabled)| {
            if disabled.unwrap_or(false) {
                return None;
            }
            let s = canvas_policy::facts::Settings::parse(raw_settings.as_deref());
            s.get("download_url")
                .and_then(|v| v.as_str())
                .filter(|u| !u.trim().is_empty())
                .map(str::to_string)
        });

    let mut content = String::from(
        "\n<h1>\n  Respondus LockDown Browser Required\n</h1>\n\n\
         <p>\n  This quiz requires Respondus LockDown Browser.  Please launch Respondus LockDown Browser to take this quiz or view your quiz results.\n</p>\n",
    );
    if let Some(url) = download_url {
        let _ = write!(
            content,
            "\n  <p>\n    If you have not already installed the browser, please download it from here:\n    \
             <a href=\"{}\">[Download Respondus LockDown Browser]</a>\n  </p>\n",
            html_escape(&url)
        );
    }

    let page = ctx.page(Page {
        crumbs: vec![Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes"))],
        active_tab: Some("quizzes".into()),
        js_env_from_view: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// 2. `GET /courses/{course_id}/quizzes/{quiz_id}/read_only`
// ---------------------------------------------------------------------------

pub async fn read_only(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| read_only_page(r, course_id, quiz_id, headers)).await
}

async fn read_only_page(req: Req, raw_course: String, raw_quiz: String, headers: HeaderMap) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#read_only non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, TAIL_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
    };
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;
    let me = shell.user.id;
    let cp = course_perms_from_shell(pool, &ctx, course_id, course_env.is_public.unwrap_or(false), me).await?;
    let now = req.ctx.clock.now_naive();
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&qdb::QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course_row, &quiz, &cp, Some(me), visible, has_gp, now).await?;
    if !rights.read_statistics {
        return quiz_unauthorized(&req, &shell, ctx, &headers, course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default()), Map::new()).await;
    }
    let ureq = crate::user_content::Req {
        ctx: &req.ctx,
        origin: &shell.base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let groups = qdb::list_quiz_groups(pool, quiz.id).await?;
    let questions = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let teasers = questions.len() > 25;
    let is_public = course_env.is_public.unwrap_or(false);
    let mut decoded_questions: Vec<(qdb::QuizQuestionRow, Value)> = Vec::with_capacity(questions.len());
    for q in questions {
        let mut qd = super::common::decode_yaml_json(q.question_data.as_deref())?.unwrap_or_else(|| json!({}));
        let qloc = format!("quiz_question_{}", q.id);
        super::edit_page::rewrite_question_display_html(&ureq, "Course", course_id, Some(me), is_public, &qloc, &mut qd).await?;
        decoded_questions.push((q, qd));
    }

    let title = quiz_display_title(&quiz, None);
    let quiz_url = format!("{}/courses/{course_id}/quizzes/{}", shell.base_url, quiz.id);
    let right_side = format!(
        "\n  <a href=\"{}\" class=\"btn button-sidebar-wide\">\n    <i class=\"icon-arrow-left\"></i>\n    Back to Quiz Page\n  </a>\n",
        html_escape(&quiz_url)
    );
    // `user_content(@quiz.description, location: "quiz_#{@quiz.id}")`
    let location = format!("quiz_{}", quiz.id);
    let uc = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: None,
        location: Some(&location),
        viewer: Some(me),
        is_public,
    };
    let desc = match quiz.description.as_deref() {
        Some(d) => crate::user_content::rewrite_html(&ureq, d, &uc).await?,
        None => String::new(),
    };

    enum RootEntry<'a> {
        Group(&'a qdb::QuizGroupRow, Vec<(&'a qdb::QuizQuestionRow, &'a Value)>),
        Question(&'a qdb::QuizQuestionRow, &'a Value),
    }
    let mut by_group: std::collections::HashMap<i64, Vec<(&qdb::QuizQuestionRow, &Value)>> = std::collections::HashMap::new();
    let mut entries: Vec<RootEntry<'_>> = Vec::new();
    for (q, qd) in &decoded_questions {
        if let Some(gid) = q.quiz_group_id {
            by_group.entry(gid).or_default().push((q, qd));
        } else {
            entries.push(RootEntry::Question(q, qd));
        }
    }
    for g in &groups {
        let mut gqs = by_group.remove(&g.id).unwrap_or_default();
        gqs.sort_by_key(|(q, _)| (q.position.unwrap_or(i32::MAX), q.id));
        entries.push(RootEntry::Group(g, gqs));
    }
    entries.sort_by_key(|e| match e {
        RootEntry::Group(g, _) => (g.position.unwrap_or(i32::MAX), g.id),
        RootEntry::Question(q, _) => (q.position.unwrap_or(i32::MAX), q.id),
    });

    let mut bank_ids: Vec<i64> = groups.iter().filter_map(|g| g.assessment_question_bank_id).collect();
    bank_ids.sort_unstable();
    bank_ids.dedup();
    let banks = if bank_ids.is_empty() {
        Vec::new()
    } else {
        qdb::quiz_group_banks(pool, &bank_ids).await?
    };
    let can_read_banks = ctx.can("read_question_banks");
    let locks = super::edit_page::Locks::default();
    let csrf = masked_csrf_token(&req);

    let mut content = String::new();
    let _ = write!(
        content,
        "\n\n\n\n<h2>Quiz Details</h2>\n\
         <div style=\"display: none;\" id=\"quiz_urls\">\n  \
         <a href=\"/courses/{course_id}/quizzes/{qid}\" class=\"update_quiz_url\">&nbsp;</a>\n  \
         <a href=\"/courses/{course_id}/quizzes/{qid}/questions\" class=\"add_question_url\">&nbsp;</a>\n  \
         <a href=\"/api/v1/courses/{course_id}/quizzes/{qid}/reorder\" class=\"reorder_questions_url\">&nbsp;</a>\n  \
         <a href=\"/courses/{course_id}/quizzes/{qid}/groups\" class=\"add_group_url\">&nbsp;</a>\n\
         </div>\n\n\n\
         <div style=\"margin-bottom: 25px;\">\n  Quiz Instructions:\n  {desc}\n</div>\n\
         <div style=\"margin-bottom: 5px;\">\n  <input type=\"checkbox\" id=\"show_question_details\"/> <label for=\"show_question_details\">Show Question Details</label>\n</div>\n\
         <div id=\"questions\" class=\"brief\">\n",
        qid = quiz.id,
    );
    for entry in &entries {
        match entry {
            RootEntry::Group(g, gqs) => {
                let bank = g.assessment_question_bank_id.and_then(|b| banks.iter().find(|x| x.0 == b));
                super::edit_page::render_question_group(
                    &mut content,
                    course_id,
                    quiz.id,
                    Some(g),
                    gqs,
                    can_read_banks,
                    &csrf,
                    locks,
                    bank,
                );
            }
            RootEntry::Question(q, qd) if teasers => {
                super::edit_page::render_question_teaser(&mut content, &req.scheme, course_id, quiz.id, Some((q, qd)));
            }
            RootEntry::Question(q, qd) => {
                super::edit_page::render_display_question(&mut content, course_id, quiz.id, Some((q, qd)), false, None, locks);
            }
        }
    }
    content.push_str(
        "</div>\n\n\
         <style>\n\
         #questions .question_holder .display_question .move {\n  display: none;\n}\n\
         #questions .question_holder .display_question .links {\n  display: none;\n}\n\
         #questions .group_top .quiz_group_form .links {\n  display: none;\n}\n\n\
         </style>\n\n",
    );
    super::edit_page::render_question_teaser_blank(&mut content, &req.scheme, course_id, quiz.id);
    super::edit_page::render_display_question(&mut content, course_id, quiz.id, None, false, None, locks);
    super::edit_page::render_display_answer(&mut content, None, None, "", "", false);
    super::edit_page::render_form_answer_template(&mut content, &req.scheme);
    super::edit_page::render_form_question_template(&mut content, locks, "200");
    super::edit_page::render_question_group(&mut content, course_id, quiz.id, None, &[], can_read_banks, &csrf, locks, None);
    super::edit_page::render_find_question_from_bank(&mut content, course_id, quiz.id);

    let mut env = Map::new();
    env.insert("QUIZZES".into(), json!({ "QUIZ": true }));
    env.insert("quiz_max_combination_count".into(), json!(200));
    let page = ctx.page(Page {
        title: Some(title.clone()),
        active_tab: Some("quizzes".into()),
        css_bundles: vec!["side_tabs_table", "quizzes"],
        js_bundles: vec!["quizzes"],
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(title, format!("/courses/{course_id}/quizzes/{}", quiz.id)),
        ],
        content,
        right_side: Some(right_side),
        env,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// 3. `GET /courses/{course_id}/quizzes/{quiz_id}/submission_html`
// ---------------------------------------------------------------------------

pub async fn submission_html(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| submission_html_inner(r, course_id, quiz_id, headers)).await
}

async fn submission_html_inner(
    req: Req,
    raw_course: String,
    raw_quiz: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#submission_html non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, TAIL_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
    };

    let me = shell.user.id;
    // Quiz#set_policy grants :preview to editors and course admins.
    let preview = req.params.get("preview").is_some()
        && (ctx.can("manage_assignments_edit") || ctx.can("read_as_admin"));
    let mut session = crate::routes::auth::session_cookie::SessionHash::from_ctx(&req.ctx);
    let sub = super::show_page::get_submission(&req, quiz.id, Some(me), preview, &mut session).await?;
    let finish = |res| {
        if preview { super::show_page::commit_session(&req, session, res) } else { res }
    };
    let completed = sub.as_ref().is_some_and(|s| {
        matches!(s.workflow_state.as_str(), "complete" | "pending_review")
    });
    if !completed {
        // `head :ok` (empty body, 200 OK, text/html, cache_buster)
        let mut res = Response::new(axum::body::Body::empty());
        *res.status_mut() = StatusCode::OK;
        let h = res.headers_mut();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
        h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Ok(finish(res));
    }

    let sub = sub.unwrap();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;
    let cp = course_perms_from_shell(pool, &ctx, course_id, course_env.is_public.unwrap_or(false), me).await?;
    let now = req.ctx.clock.now_naive();
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&qdb::QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course_row, &quiz, &cp, Some(me), visible, has_gp, now).await?;

    let current_quiz_ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let qs_attachments = qdb::quiz_submission_attachments(pool, sub.id).await?;
    let results_visible = results_visible_for_user(&quiz, &sub, rights.review_grades);
    let show_correct = show_correct_answers_for_user(&quiz, &sub, rights.grade, Some(me), now);
    let ureq = crate::user_content::Req {
        ctx: &req.ctx,
        origin: &shell.base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let html = render_quiz_submission_results_html(
        &ureq,
        Some(me),
        cp.course_is_public,
        &shell.base_url,
        course_id,
        &quiz,
        &sub,
        current_quiz_ver,
        sub.attempt.unwrap_or(1),
        true,
        results_visible,
        show_correct,
        rights.grade,
        rights.update,
        false,
        false,
        shell.user.name.as_deref().unwrap_or(""),
        &qs_attachments,
        false,
        now,
        None,
    )
    .await?;

    if quiz.one_time_results
        && !rights.preview
        && !sub.is_settings_only()
        && results_visible
        && !sub.has_seen_results.unwrap_or(false)
    {
        qdb::mark_quiz_submission_results_seen(pool, sub.id)
            .await
            .map_err(Fallback::after_write)?;
    }

    let mut res = Response::new(axum::body::Body::from(html));
    *res.status_mut() = StatusCode::OK;
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(finish(res))
}

// ---------------------------------------------------------------------------
// 4. `GET /courses/{course_id}/quizzes/{quiz_id}/submissions` (`quiz_submissions#index`)
// ---------------------------------------------------------------------------

pub async fn quiz_submissions_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let headers = parts.headers.clone();
    let xhr = crate::page::error_pages::is_xhr(&headers);
    if super::classic_writes::wants_json(headers.get(header::ACCEPT).and_then(|a| a.to_str().ok()), xhr) {
        let req = Request::from_parts(parts.clone(), body);
        return crate::api::serve_json(app, req, move |call| async move {
            if let Some(response) = crate::routes::courses::require_user(&call)? {
                let response = crate::routes::courses::non_api_json(Ok(response))?;
                return Ok(crate::routes::auth::login_redirect::halted_before_cache_buster(response));
            }
            let req = Req::from_parts(call.ctx, &parts);
            quiz_submissions_index_inner(req, facts, course_id, quiz_id, headers).await
        }).await;
    }
    let req = Request::from_parts(parts, body);
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| {
        quiz_submissions_index_inner(r, facts, course_id, quiz_id, headers)
    }).await
}

async fn quiz_submissions_index_inner(
    req: Req,
    facts: crate::rescue::RequestFacts,
    raw_course: String,
    raw_quiz: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quiz_submissions#index non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(
        &req, &shell, course_id, &["read", "manage_grades", "view_all_grades"],
    ).await?;
    let pool = req.ctx.app.db.default_pool();
    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::NoTab)).await;
    };

    if req.params.get("zip").is_some() {
        let xhr = crate::page::error_pages::is_xhr(&headers);
        let json = super::classic_writes::wants_json(headers.get(header::ACCEPT).and_then(|a| a.to_str().ok()), xhr);
        if !ctx.can("manage_grades") && !ctx.can("view_all_grades") {
            let public = penv::course_env(pool, course_id).await?.filter(|c| c.is_public.unwrap_or(false))
                .and_then(|c| c.name);
            // The failed authorized_action already rendered. The else
            // branch tries to redirect, raising DoubleRenderError.
            let response = if json {
                crate::api::ApiError::Unauthorized.render(crate::api::Encoding::from_headers(&headers))
            } else {
                let res = super::not_found::quiz_unauthorized_on(
                    &req, &shell, ctx, &headers, public, Map::new(), None,
                ).await?;
                crate::routes::auth::login_redirect::halted_before_cache_buster(res)
            };
            let act = crate::rescue::Action {
                controller: "quizzes/quiz_submissions",
                action: "index",
                path_params: &[("course_id", &raw_course), ("quiz_id", &raw_quiz), ("format", crate::api::error_report::NIL)],
                format_json: false,
                context: Some(("Course", course_id)),
            };
            let raised = crate::rescue::Raised {
                class: "AbstractController::DoubleRenderError",
                message: crate::rescue::DOUBLE_RENDER,
            };
            crate::rescue::log_only(&req.ctx, &facts, &act, &raised).await?;
            return Ok(response);
        }
        use crate::routes::submissions::{ZipSource, submission_zip};
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: req.params.clone(),
            origin: req.base_url(),
            enc: crate::api::Encoding::default(),
        };
        let response = submission_zip(
            &call, course_id, ctx.course.root_account_id, ZipSource::Quiz(quiz.id, quiz.assignment_id), json,
        ).await?;
        return Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, response));
    }

    let loc = format!("{}/courses/{course_id}/quizzes/{}", shell.base_url, quiz.id);
    let mut res = crate::redirect::found(&loc);
    let h = res.headers_mut();
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

#[allow(dead_code)]
fn _keep(_: Map<String, Value>, _: Value) {
    let _ = json!(null);
}
