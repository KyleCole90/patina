//! Additional Classic Quiz routes:
//! - `POST /api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files`
//!   (`Quizzes::QuizSubmissionFilesController#create`)
//! - `GET  /courses/{course_id}/quizzes/{quiz_id}/statistics`
//!   (`Quizzes::QuizzesController#statistics` — React `quiz_statistics` page)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
use serde_json::{Value, json};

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
    let visible = quiz_visible_to_user(&quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs)?;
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
    let body_bytes = axum::body::to_bytes(outcome.response.into_body(), 1024 * 1024)
        .await
        .map_err(|_| Fallback("quiz_submission_files read preflight body"))?;
    let inner: Value = serde_json::from_slice(&body_bytes)
        .map_err(|_| Fallback("quiz_submission_files parse preflight json"))?;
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
    page::serve(app, req, move |req| {
        quizzes_statistics_page_inner(req, course, id)
    })
    .await
}

async fn quizzes_statistics_page_inner(
    req: Req,
    raw_course: String,
    raw_quiz: String,
) -> Result<Response, Fallback> {
    if raw_course.contains('.') || raw_quiz.contains('.') {
        return Err(Fallback("quizzes#statistics format suffix"));
    }
    let Some(course_id) = parse_id(&raw_course)? else {
        return Err(Fallback("quizzes#statistics non-numeric course_id"));
    };
    let Some(quiz_id) = parse_id(&raw_quiz)? else {
        return Err(Fallback("quizzes#statistics non-numeric quiz_id"));
    };

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, EXTRA_PAGE_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback("quizzes#statistics course env"))?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback("quizzes#statistics course row"))?;

    let Some(quiz) = qdb::find_course_quiz(pool, course_id, quiz_id).await? else {
        return Err(Fallback("quizzes#statistics quiz not found"));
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
        return Err(Fallback("quizzes#statistics unauthorized"));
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
        active_tab: Some("quizzes"),
        context_in_env: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
