//! Additional `courses` and `context` actions:
//! - `GET /courses/{course_id}/statistics` (`courses#statistics` HTML & JSON — 2 reqs)
//! - `GET /courses/{course_id}/copy` (`courses#copy` — 20 reqs)
//! - `POST /courses/{course_id}/copy` (`courses#copy_course` — 8 reqs)
//! - `GET /courses/{course_id}/users/{id}` (`context#roster_user` — 15 reqs)
//! - `DELETE /courses/{course_id}/unenroll/{id}` (`courses#unenroll_user` — 10 reqs)
//! - `DELETE /courses/{course_id}/conclude_user/{id}` (`courses#conclude_user` — 2 reqs)
//! - `POST /courses/{course_id}/unconclude_user/{id}` (`courses#unconclude_user` — 2 reqs)
//! - `POST /courses/{course_id}/enroll_users` (`courses#enroll_users` — 8 reqs)
//! - `POST /courses/{course_id}/student_view` & `/{redirect_to_referer}` (`courses#student_view` — 9 reqs)
//! - `DELETE /courses/{course_id}/student_view` (`courses#leave_student_view` — 1 req)
//! - `DELETE /courses/{course_id}/test_student` (`courses#reset_test_student` — 1 req)
//! - `POST /courses/{course_id}/enrollment_invitation` (`courses#enrollment_invitation` — 2 reqs)
//! - `GET /groups/{group_id}/users` (`context#roster` on groups — 12 reqs)
//! - `GET /groups/{group_id}/user_services` (`context#roster_user_services` on groups — 2 reqs)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_core::yaml::RubyValue;
use canvas_db::courses_rows::{self as cdb, NewCourseRow};
use canvas_db::courses_settings_rows::{self as sdb, ArEnrollmentRow};
use canvas_db::enrollments_store as estore;
use canvas_db::feature_flags::ContextRef;
use canvas_db::migrations_rows::{self as mdb, NewContentMigration};
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::error_pages::ErrorAt;
use crate::page::nav::Crumb;
use crate::page::{self, CourseShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::auth::login_redirect::cache_buster_after_action;
use crate::routes::auth::session_cookie::{SessionHash, clean_return_to};
use crate::routes::courses::settings::random_uuid;
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user,
    strip_json, unauthorized,
};

const STATS_RIGHTS: &[&str] = &["read_reports"];
const COPY_RIGHTS: &[&str] = &["read", "read_as_admin"];

// ============================================================================
// Route handlers
// ============================================================================

pub async fn course_statistics(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_statistics_page(r, course_id, headers)).await
}

/// `GET /courses/:id/statistics.json`.
pub async fn course_statistics_json(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    api::serve(app, req, move |call| async move {
        // `require_user`'s 401 halts before `cache_buster` runs
        let buster = !xhr && call.ctx.login.is_some();
        let mut res = super::non_api_json(course_statistics_json_action(call, course_id, lang).await)?;
        if buster {
            super::w16_b2::apply_cache_buster(&mut res, false);
        }
        Ok(res)
    })
    .await
}

pub async fn course_copy_get(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| course_copy_page(r, course_id, headers)).await
}

pub async fn course_copy_post(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let res = course_copy_post_action(call, course_id, lang).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn roster_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| roster_user_page(r, course_id, id, headers)).await
}

pub async fn unenroll_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| {
        unenroll_user_action(call, course_id, id, lang, xhr)
    })
    .await
}

pub async fn unenroll_user_post(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let hdr_ov = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase());
    api::serve_json(app, req, move |call| async move {
        let m = call
            .params
            .get("_method")
            .map(|s| s.to_ascii_lowercase())
            .or(hdr_ov);
        if m.as_deref() == Some("delete") {
            unenroll_user_action(call, course_id, id, lang, xhr).await
        } else {
            // config/routes.rb has only `delete "unenroll/:id"`
            Err(Fallback::method_override_or_no_route(m.as_deref()))
        }
    })
    .await
}

pub async fn conclude_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| {
        conclude_user_action(call, course_id, id, true, lang, xhr)
    })
    .await
}

pub async fn conclude_user_post(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let hdr_ov = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase());
    api::serve_json(app, req, move |call| async move {
        let m = call
            .params
            .get("_method")
            .map(|s| s.to_ascii_lowercase())
            .or(hdr_ov);
        if m.as_deref() == Some("delete") {
            conclude_user_action(call, course_id, id, true, lang, xhr).await
        } else {
            // config/routes.rb has only `delete "conclude_user/:id"`
            Err(Fallback::method_override_or_no_route(m.as_deref()))
        }
    })
    .await
}

pub async fn unconclude_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| {
        conclude_user_action(call, course_id, id, false, lang, xhr)
    })
    .await
}

pub async fn enroll_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    api::serve_json(app, req, move |call| async move {
        let res = super::non_api_json(enroll_users_action(call, course_id, lang).await)?;
        // Explicit role and conclusion errors finish the action. A halted
        // authentication or permission check skips its after_action.
        if res.status().is_success() || res.status() == StatusCode::BAD_REQUEST {
            Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
        } else {
            Ok(res)
        }
    })
    .await
}

pub async fn student_view(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let is_get = req.method() == axum::http::Method::GET;
    // `request.xhr?` skips the `cache_buster` after_action
    let xhr = crate::routes::inbox::is_xhr(&req);
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve_json(app.clone(), Request::from_parts(parts, body), move |call| {
        student_view_action(call, course_id, None, headers, lang, is_get)
    })
    .await;
    let res = cache_buster_after_action(xhr, res);
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

pub async fn student_view_with_redirect(
    State(app): State<AppState>,
    Path((course_id, redir)): Path<(String, String)>,
    req: Request,
) -> Response {
    let is_get = req.method() == axum::http::Method::GET;
    // `request.xhr?` skips the `cache_buster` after_action
    let xhr = crate::routes::inbox::is_xhr(&req);
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let again = parts.clone();
    let res = api::serve_json(app.clone(), Request::from_parts(parts, body), move |call| {
        student_view_action(call, course_id, Some(redir), headers, lang, is_get)
    })
    .await;
    let res = cache_buster_after_action(xhr, res);
    crate::routes::files::render_unauthorized_marker(app, again, res).await
}

pub async fn leave_student_view(
    State(app): State<AppState>,
    Path(_course_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let res = api::serve_json(app, req, move |call| leave_student_view_action(call, headers)).await;
    cache_buster_after_action(xhr, res)
}

pub async fn reset_test_student(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let res = api::serve_json(app, req, move |call| reset_test_student_action(call, course_id, lang, headers)).await;
    cache_buster_after_action(xhr, res)
}

/// `POST /courses/:id/test_student` with `_method=delete` (Rack::MethodOverride).
pub async fn post_reset_test_student(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let res = api::serve_json(app, req, move |call| async move {
        if call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("delete")) {
            reset_test_student_action(call, course_id, lang, headers).await
        } else {
            // config/routes.rb has only `delete "test_student"`
            Err(Fallback::method_override_or_no_route(call.params.get("_method")))
        }
    })
    .await;
    cache_buster_after_action(xhr, res)
}

pub async fn enrollment_invitation(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let xhr = crate::routes::inbox::is_xhr(&req);
    let res = api::serve_json(app, req, move |call| enrollment_invitation_action(call, course_id, headers, lang)).await;
    cache_buster_after_action(xhr, res)
}

pub async fn group_roster(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| {
        crate::routes::groups_collab::pages::group_roster_page_with_headers(r, group_id, headers)
    })
    .await
}

pub async fn group_user_services(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| group_user_services_page(r, group_id, headers)).await
}

// ============================================================================
// GET /courses/:course_id/statistics
// ============================================================================

async fn course_statistics_json_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    crate::api::format::segment(&raw_course)?;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "read_reports"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    // Rails `statistics` renders `format.json { render json: @categories }` where `@categories` is nil.
    Ok(call.json(Value::Null))
}

async fn course_statistics_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let l = shell.locale.as_str();
    let ctx = CourseShell::load(&req, &shell, cid, STATS_RIGHTS).await?;
    if !ctx.can("read_reports") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", cid, None)));
    }
    let pool = req.ctx.app.db.default_pool();
    let course = cdb::course_by_id(pool, cid).await?.ok_or_else(|| Fallback::after_write("course row"))?;
    let stats = cdb::course_statistics_counts(pool, cid).await?;
    // `@context.quizzes.active.map { |q| (q.quiz_data || []).length }.sum`
    let mut quiz_question_count = 0usize;
    for raw in stats.quiz_data.iter().flatten() {
        use canvas_core::yaml::Value as Y;
        quiz_question_count += match crate::api::raised::yaml(raw)? {
            Y::Nil => 0,
            Y::Array(a) => a.len(),
            Y::Hash(h) | Y::HashWithIndifferentAccess(h) => h.len(),
            Y::Str(t) => t.chars().count(),
            _ => return Err(Fallback::nil_method("length")),
        };
    }

    let course_name = course.name.as_deref().unwrap_or("");
    // `Course#storage_quota`: the column, the account's (inherited) default,
    // then `Account::DEFAULT_STORAGE_QUOTA`
    let quota_bytes = match course.storage_quota {
        Some(q) => q,
        None => cdb::account_chain(pool, course.account_id)
            .await?
            .iter()
            .find_map(|a| a.default_storage_quota)
            .unwrap_or(500_000_000),
    };
    let allotted = format_size_mb(quota_bytes);
    let uploaded = format_size_mb(stats.files_size);
    let files_label = escape_html(&crate::i18n::t_count(
        l,
        "courses.statistics.file_count",
        "1 file",
        "%{count} files",
        stats.file_count,
        &[],
    ));

    let mut env = Map::new();
    env.insert(
        "RECENT_STUDENTS_URL".into(),
        json!(format!("{}/api/v1/courses/{cid}/recent_students", req.base_url())),
    );

    let ti = |s: &str| escape_html(&crate::i18n::t_inferred(l, s, &[]));
    let h1 = escape_html(&crate::i18n::t_inferred(l, "Statistics for %{course}", &[("course", course_name)]));
    let t_totals = ti("Totals");
    let t_asgs = ti("Assignments");
    let t_students = ti("Students");
    let t_storage = ti("File Storage");
    let h_running = ti("Running Totals");
    let t_disc = ti("Discussions");
    let t_disc_posts = ti("Discussion Posts");
    let t_asg_groups = ti("Assignment Groups");
    let t_course_rub = ti("Course Rubrics");
    let t_all_rub = ti("All Rubrics");
    let t_active_stu = ti("Active Students");
    let t_unacc_stu = ti("Unaccepted Students");
    let t_quizzes = ti("Quizzes");
    let t_q_qs = ti("Quiz Questions");
    let t_q_subs = ti("Quiz Submissions");
    let h_asg_usage = ti("Assignments Usage Report");
    let th_sub_type = ti("Submission Type");
    let th_num_asgs = ti("# Assignments");
    let th_num_subs = ti("# Submissions");
    let th_all_asgs = ti("All Assignments");
    let t_upload = ti("File Upload");
    let t_text = ti("Text Entry");
    let t_url = ti("Website URL");
    let t_quiz = ti("Quiz");
    let t_disc_topic = ti("Discussion Topic");
    let t_stu_annot = ti("Student Annotation");
    let h_recent = escape_html(&crate::i18n::t(
        l,
        "courses.statistics.headings.students",
        "Recently Logged-In Users",
        &[],
    ));
    let lbl_allotted = escape_html(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "courses.statistics.labels.allotted_storage", "Allotted Storage", &[]),
    ));
    let lbl_uploaded = escape_html(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "courses.statistics.labels.uploaded_files", "Uploaded Files", &[]),
    ));
    let left = crate::i18n::direction(l, "left");
    let right = crate::i18n::direction(l, "right");
    let media_row = if stats.media_file_count > 0 {
        let lbl_media = escape_html(&crate::i18n::before_label(
            l,
            &crate::i18n::t(l, "courses.statistics.labels.media_files", "Media Files", &[]),
        ));
        let media_label = escape_html(&crate::i18n::t_count(
            l,
            "courses.statistics.file_count",
            "1 file",
            "%{count} files",
            stats.media_file_count,
            &[],
        ));
        format!(
            "        <tr><td>{lbl_media}</td><td style=\"padding-{left}: 10px; text-align: {right};\">{}</td><td style=\"padding-{left}: 10px; text-align: {right};\">{media_label}</td></tr>\n",
            format_size_mb(stats.media_files_size)
        )
    } else {
        String::new()
    };

    let content = format!(
        "<div style=\"padding: 0 20px;\" id=\"stats\">\n\
  <h1>{h1}</h1>\n\
  <div id=\"reports-tabs\" style=\"display:none;\">\n\
    <ul>\n\
      <li><a href=\"#tab-totals\">{t_totals}</a></li>\n\
      <li><a href=\"#tab-assignments\">{t_asgs}</a></li>\n\
      <li><a href=\"#tab-students\" id=\"students_stats_tab\">{t_students}</a></li>\n\
      <li><a href=\"#tab-files\">{t_storage}</a></li>\n\
    </ul>\n\
    <div class=\"stats\" id=\"tab-totals\">\n\
      <h2>{h_running}</h2>\n\
      <table>\n\
        <tr><td>{t_disc}</td><td>{topics}</td></tr>\n\
        <tr><td class=\"indent\">{t_disc_posts}</td><td class=\"indent\">{entries}</td></tr>\n\
        <tr><td>{t_asgs}</td><td>{assignments_total}</td></tr>\n\
        <tr><td class=\"indent\">{t_asg_groups}</td><td class=\"indent\">{assignment_groups}</td></tr>\n\
        <tr><td class=\"indent\">{t_course_rub}</td><td class=\"indent\">{course_rubrics}</td></tr>\n\
        <tr><td class=\"indent\">{t_all_rub}</td><td class=\"indent\">{all_rubrics}</td></tr>\n\
        <tr><td>{t_active_stu}</td><td>{active_students}</td></tr>\n\
        <tr><td class=\"indent\">{t_unacc_stu}</td><td class=\"indent\">{inactive_students}</td></tr>\n\
        <tr><td>{t_quizzes}</td><td class=\"quiz_count\">{quiz_count}</td></tr>\n\
        <tr><td class=\"indent\">{t_q_qs}</td><td class=\"indent quiz_question_count\">{quiz_question_count}</td></tr>\n\
        <tr><td class=\"indent\">{t_q_subs}</td><td class=\"indent quiz_submission_count\">{quiz_submission_count}</td></tr>\n\
      </table>\n\
    </div>\n\
    <div class=\"stats\" id=\"tab-assignments\">\n\
      <h2>{h_asg_usage}</h2>\n\
      <table>\n\
        <thead><tr><th>{th_sub_type}</th><th>{th_num_asgs}</th><th>{th_num_subs}</th></tr></thead>\n\
        <tfoot><tr><th>{th_all_asgs}</th><th>{submittable_assignments}</th><th>{total_submissions}</th></tr></tfoot>\n\
        <tbody>\n\
          <tr><td>{t_upload}</td><td>{a_upload}</td><td>{s_upload}</td></tr>\n\
          <tr><td>{t_text}</td><td>{a_text}</td><td>{s_text}</td></tr>\n\
          <tr><td>{t_url}</td><td>{a_url}</td><td>{s_url}</td></tr>\n\
          <tr><td>{t_quiz}</td><td>{a_quiz}</td><td>{s_quiz}</td></tr>\n\
          <tr><td>{t_disc_topic}</td><td>{a_disc}</td><td>{s_disc}</td></tr>\n\
          <tr><td>{t_stu_annot}</td><td id=\"student-annotation-assignment-count\">{a_annot}</td><td id=\"student-annotation-submission-count\">{s_annot}</td></tr>\n\
        </tbody>\n\
      </table>\n\
    </div>\n\
    <div id=\"tab-students\">\n\
      <h2>{h_recent}</h2>\n\
      <ul class=\"item_list\"></ul>\n\
    </div>\n\
    <div class=\"stats\" id=\"tab-files\">\n\
      <h2>{t_storage}</h2>\n\
      <table>\n\
        <tr><td>{lbl_allotted}</td><td style=\"padding-{left}: 10px; text-align: {right};\">{allotted}</td><td></td></tr>\n\
        <tr><td>{lbl_uploaded}</td><td style=\"padding-{left}: 10px; text-align: {right};\">{uploaded}</td><td style=\"padding-{left}: 10px; text-align: {right};\">{files_label}</td></tr>\n\
{media_row}      </table>\n\
    </div>\n\
  </div>\n\
</div>",
        topics = stats.total_topics,
        entries = stats.total_entries,
        assignments_total = stats.assignments_total,
        assignment_groups = stats.assignment_groups,
        course_rubrics = stats.course_rubrics,
        all_rubrics = stats.all_rubrics,
        active_students = stats.active_students,
        inactive_students = stats.inactive_students,
        submittable_assignments = stats.submittable_assignments,
        total_submissions = stats.total_submissions,
        a_upload = stats.a_upload,
        s_upload = stats.s_upload,
        a_text = stats.a_text,
        s_text = stats.s_text,
        a_url = stats.a_url,
        s_url = stats.s_url,
        a_quiz = stats.a_quiz,
        s_quiz = stats.s_quiz,
        a_disc = stats.a_disc,
        s_disc = stats.s_disc,
        a_annot = stats.a_annot,
        s_annot = stats.s_annot,
        allotted = allotted,
        uploaded = uploaded,
        files_label = files_label,
        quiz_count = stats.quiz_count,
        quiz_submission_count = stats.quiz_submission_count,
    );

    let stats_title = crate::i18n::t(l, "courses.statistics.page_title", "Course Statistics", &[]);
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&stats_title, course_name])),
        js_bundles: vec!["course_statistics"],
        css_bundles: vec!["statistics"],
        env,
        crumbs: vec![Crumb::text(crate::i18n::t(l, "crumbs.stats", "Statistics", &[]))],
        active_tab: Some("settings".into()),
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `number_to_human_size_mb`: base 1000, `truncate(2)`, Ruby `Float#to_s`.
fn format_size_mb(bytes: i64) -> String {
    const UNITS: [&str; 9] = ["B", "KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"];
    let base = 1000.0_f64;
    let exponent = if (bytes as f64) < base {
        0
    } else {
        (((bytes as f64).ln() / base.ln()) as usize).min(UNITS.len() - 1)
    };
    let n = bytes as f64 / base.powi(exponent as i32);
    let t = (n * 100.0).trunc() / 100.0;
    let mut out = format!("{t}");
    if !out.contains('.') {
        out.push_str(".0");
    }
    format!("{out} {}", UNITS[exponent])
}

/// `with_indifferent_access` all the way down.
fn indifferent(v: RubyValue) -> RubyValue {
    match v {
        RubyValue::Hash(pairs) | RubyValue::HashWithIndifferentAccess(pairs) => {
            RubyValue::HashWithIndifferentAccess(pairs.into_iter().map(|(k, v)| (k, indifferent(v))).collect())
        }
        RubyValue::Array(items) => RubyValue::Array(items.into_iter().map(indifferent).collect()),
        other => other,
    }
}

// ============================================================================
// GET / POST /courses/:course_id/copy (`courses#copy` & `courses#copy_course`)
// ============================================================================

async fn course_copy_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let ctx = CourseShell::load_any_root(&req, &shell, cid, COPY_RIGHTS).await?;
    if !ctx.can("read_as_admin") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", cid, None)));
    }

    let pool = req.ctx.app.db.default_pool();
    let course = cdb::course_by_id(pool, cid).await?.ok_or_else(|| Fallback::after_write("course row"))?;
    let me = shell.user.id;
    let domain_root_id = req.ctx.domain_root_account.id;
    let acct_ids = vec![
        AccountId(course.account_id),
        AccountId(course.root_account_id),
        AccountId(domain_root_id),
    ];
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        accounts: acct_ids,
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(Fallback::after_write)?;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let (can_manage_courses_admin, can_create_on_course_account) = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |fl| {
            let policy = Policy::new(&facts, fl, now);
            let acct = &facts.accounts[&AccountId(course.account_id)];
            (
                policy.grants(acct, Some(UserId(me)), "manage_courses_admin"),
                policy.grants(acct, Some(UserId(me)), "create_courses"),
            )
        })
        .await?;
    // `account.grants_any_right?(.., :create_courses, :manage_courses_admin)`,
    // else `@domain_root_account.manually_created_courses_account` (found or made)
    let can_create_target = if can_manage_courses_admin || can_create_on_course_account {
        can_create_on_course_account
    } else {
        let mcc = super::manually_created_courses_account(pool, domain_root_id, now).await?;
        let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(mcc)], ..Default::default() };
        let mcc_facts = load_groups(pool, &scope).await.map_err(Fallback::after_write)?;
        PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |fl| {
                Policy::new(&mcc_facts, fl, now).grants(&mcc_facts.accounts[&AccountId(mcc)], Some(UserId(me)), "create_courses")
            })
            .await
            .map_err(Fallback::after_write)?
    };
    if !can_create_target {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", cid, None)));
    }

    let site_target = FlagTarget::load(&fenv, ContextRef::Account(shell.site_admin))
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("courses#copy site flag target"))?;
    let root_target = FlagTarget::load(&fenv, ContextRef::Account(course.root_account_id))
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("courses#copy root flag target"))?;
    let course_target = FlagTarget::load(&fenv, ContextRef::Course(cid))
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("courses#copy course flag target"))?;

    let instui_copy = fenv
        .feature_enabled(&site_target, "instui_for_course_copy_page")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let quizzes_next_enabled_flag = fenv
        .feature_enabled(&course_target, "quizzes_next")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let quizzes_next_allowed_root = fenv
        .feature_allowed(&root_target, "quizzes_next")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let new_quizzes_migration_flag = fenv
        .feature_enabled(&root_target, "new_quizzes_migration")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let migrate_by_default_flag = fenv
        .feature_enabled(&root_target, "migrate_to_new_quizzes_by_default")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let require_migration_flag = fenv
        .feature_enabled(&root_target, "require_migration_to_new_quizzes")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let bank_migrations_flag = fenv
        .feature_enabled(&site_target, "new_quizzes_bank_migrations")
        .await
        .map_err(crate::routes::courses::flag_error)?;
    let unattached_bank_flag = fenv
        .feature_enabled(&site_target, "new_quizzes_unattached_bank_migrations")
        .await
        .map_err(crate::routes::courses::flag_error)?;

    let has_quiz_lti_tool = if quizzes_next_enabled_flag {
        let chain = cdb::account_chain(pool, course.account_id).await?;
        let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
        cdb::course_has_quiz_lti_tool(pool, cid, &chain_ids).await?
    } else {
        false
    };
    let nq_enabled = quizzes_next_enabled_flag && has_quiz_lti_tool;
    let nq_import = quizzes_next_enabled_flag;
    let nq_migration = quizzes_next_allowed_root && new_quizzes_migration_flag;
    let nq_migration_default = migrate_by_default_flag || require_migration_flag;
    let nq_unattached_bank =
        quizzes_next_enabled_flag && new_quizzes_migration_flag && bank_migrations_flag && unattached_bank_flag;

    let l = shell.locale.as_str();
    let (course_gs_inactive, asg_gs_inactive) =
        sdb::course_export_warning_flags(pool, cid, course.grading_standard_id).await?;
    let mut warnings: Vec<String> = Vec::new();
    if course_gs_inactive {
        warnings.push(crate::i18n::t_inferred(
            l,
            "The course is associated with an archived or deleted grading scheme and the grading scheme may not be exported.",
            &[],
        ));
    }
    if asg_gs_inactive {
        warnings.push(crate::i18n::t_inferred(
            l,
            "Some assignments are associated with an archived or deleted grading scheme and the grading scheme may not be exported.",
            &[],
        ));
    }

    // `datetime_string(date, :verbose)` in `Time.zone`
    let zone = shell.zone()?;
    let old_start = course.start_at.map(|d| crate::i18n::datetime_string_verbose(l, d.with_clock(zone.utc_to_local(d.representative))));
    let old_end = course.conclude_at.map(|d| crate::i18n::datetime_string_verbose(l, d.with_clock(zone.utc_to_local(d.representative))));

    let mut env = Map::new();
    if !warnings.is_empty() {
        env.insert("EXPORT_WARNINGS".into(), json!(warnings));
    }
    env.insert("OLD_START_DATE".into(), json!(old_start));
    env.insert("OLD_END_DATE".into(), json!(old_end));
    env.insert("QUIZZES_NEXT_ENABLED".into(), json!(nq_enabled));
    env.insert("NEW_QUIZZES_IMPORT".into(), json!(nq_import));
    env.insert("NEW_QUIZZES_MIGRATION".into(), json!(nq_migration));
    env.insert("NEW_QUIZZES_MIGRATION_DEFAULT".into(), json!(nq_migration_default));
    env.insert("NEW_QUIZZES_MIGRATION_REQUIRED".into(), json!(require_migration_flag));
    env.insert(
        "NEW_QUIZZES_UNATTACHED_BANK_MIGRATIONS".into(),
        json!(nq_unattached_bank),
    );

    let (content, js_bundles) = if instui_copy {
        (
            "<div id=\"instui_course_copy\"></div>\n".to_string(),
            vec!["copy_course"],
        )
    } else {
        let course_name = course.name.as_deref().unwrap_or("");
        let course_code = course.course_code.as_deref().unwrap_or("");
        let base_url = req.base_url();
        let csrf_input = if req.ctx.csrf.protect {
            let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
            getrandom::fill(&mut pad).expect("OS randomness");
            let tok = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
            format!(
                "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
                escape_html(&tok)
            )
        } else {
            String::new()
        };
        let mut html = String::with_capacity(4096);
        let h1 = escape_html(&crate::i18n::t(l, "courses.copy.headings.copy_course", "Copy %{course}", &[("course", course_name)]));
        let details = escape_html(&crate::i18n::t(l, "courses.copy.details", "Please enter the details for the new course.", &[]));
        let lbl_name = escape_html(&crate::i18n::t(l, "courses.copy.name", "Name", &[]));
        let lbl_code = escape_html(&crate::i18n::t(l, "courses.copy.course_code", "Course Code", &[]));
        let lbl_start = escape_html(&crate::i18n::t(l, "courses.copy.start_at", "Start Date", &[]));
        let sr_starts = escape_html(&crate::i18n::t_inferred(l, "Course starts at", &[]));
        let lbl_end = escape_html(&crate::i18n::t(l, "courses.copy.conclude_at", "End Date", &[]));
        let sr_ends = escape_html(&crate::i18n::t_inferred(l, "Course ends at", &[]));
        let prompt = escape_html(&crate::i18n::datepicker_screenreader_prompt(l));
        let date_fmt = escape_html(&crate::i18n::t(l, "helpers.accessible_date_format", "YYYY-MM-DD hh:mm", &[]));
        html.push_str("<div id=\"warning_messages_modal_container\"></div>\n\n\n");
        html.push_str(&format!("<h1>{h1}</h1>\n"));
        html.push_str(&format!("<p>\n  {details}\n</p>\n"));
        html.push_str(&format!(
            "<form id=\"copy_course_form\" class=\"form-horizontal\" action=\"{base_url}/courses/{cid}/copy\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf_input}\n\n"
        ));
        html.push_str(&format!(
            "  <div class=\"control-group\">\n    <label class=\"control-label\"><strong>{lbl_name}</strong></label>\n    <div class=\"controls\"><input value=\"{}\" type=\"text\" name=\"course[name]\" id=\"course_name\" /></div>\n  </div>\n\n",
            escape_html(course_name)
        ));
        html.push_str(&format!(
            "  <div class=\"control-group\">\n    <label class=\"control-label\"><strong>{lbl_code}</strong></label>\n    <div class=\"controls\"><input value=\"{}\" type=\"text\" name=\"course[course_code]\" id=\"course_course_code\" /></div>\n  </div>\n",
            escape_html(course_code)
        ));
        let start_val = old_start.as_deref().unwrap_or("");
        let end_val = old_end.as_deref().unwrap_or("");
        html.push_str(&format!(
            "  <div class=\"control-group\">\n    <label class=\"control-label\">\n      <strong>{lbl_start}</strong>\n    </label>\n    <label class=\"screenreader-only\" id=\"course_starts_at_label\">\n      {sr_starts}\n      {prompt}\n    </label>\n    <div class=\"controls\">\n      <input class=\"datetime_field\" style=\"width: 165px;\" value=\"{}\" aria-labelledby=\"course_starts_at_label\" data-tooltip=\"\" title=\"{date_fmt}\" type=\"text\" name=\"course[start_at]\" id=\"course_start_at\" />\n    </div>\n  </div>\n",
            escape_html(start_val)
        ));
        html.push_str(&format!(
            "  <div class=\"control-group\">\n    <label class=\"control-label\">\n      <strong>{lbl_end}</strong>\n    </label>\n    <label class=\"screenreader-only\" id=\"course_ends_at_label\">\n      {sr_ends}\n      {prompt}\n    </label>\n    <div class=\"controls\">\n      <input class=\"datetime_field\" style=\"width: 165px;\" value=\"{}\" aria-labelledby=\"course_ends_at_label\" data-tooltip=\"\" title=\"{date_fmt}\" type=\"text\" name=\"course[conclude_at]\" id=\"course_conclude_at\" />\n    </div>\n  </div>\n",
            escape_html(end_val)
        ));
        if can_manage_courses_admin {
            let mut terms = cdb::root_account_active_terms(pool, course.root_account_id).await?;
            terms.sort_by_key(|t| (t.2.is_some(), t.2, t.0));
            let lbl_term = escape_html(&crate::i18n::t(l, "courses.copy.enrollment_term_id", "Term", &[]));
            let default_term = crate::i18n::t(l, "account.default_term_name", "Default Term", &[]);
            html.push_str(&format!("  <div class=\"control-group\">\n    <label class=\"control-label\"><strong>{lbl_term}</strong></label>\n\n    <div class=\"controls\">\n      <select name=\"course[enrollment_term_id]\" id=\"course_enrollment_term_id\">\n"));
            for (tid, tname, _) in &terms {
                let sel = if *tid == course.enrollment_term_id { " selected" } else { "" };
                let shown = if tname == "Default Term" { default_term.as_str() } else { tname.as_str() };
                html.push_str(&format!(
                    "        <option value=\"{}\"{}>{}</option>\n",
                    tid,
                    sel,
                    escape_html(shown)
                ));
            }
            html.push_str("      </select>\n    </div>\n  </div>\n");
        }
        let lbl_content = escape_html(&crate::i18n::t(l, "courses.copy.content_label", "Content", &[]));
        let lbl_all = escape_html(&crate::i18n::t(l, "courses.copy.select_all_content", "All content", &[]));
        let sub1 = escape_html(&crate::i18n::t(
            l,
            "courses.copy.select_all_content_subtext",
            "The following content types will be imported: Course Settings, Syllabus Body, Modules, Assignments, Quizzes, Question Banks, Discussion Topics, Pages, Announcements, Rubrics, Files, and Calendar Events.",
            &[],
        ));
        let sub2 = escape_html(&crate::i18n::t(
            l,
            "courses.copy.select_all_content_subtext_continued",
            "Feature Options aren't imported and must be enabled manually in the new course's Settings.",
            &[],
        ));
        html.push_str(&format!(
            "  <div class=\"control-group\">\n    <div class=\"control-label\">\n      <strong>{lbl_content}</strong>\n    </div>\n\n    <div class=\"controls\">\n      <div class=\"radio\">\n        <label>\n          <input type=\"radio\" name=\"selective_import\" checked value=false>\n          {lbl_all}\n          <br />\n          {sub1}\n          <br />\n          {sub2}\n        </label>\n      </div>\n\n"
        ));
        if !cdb::master_course_ids(pool, &[cid]).await?.is_empty() {
            let bp_lbl = escape_html(&crate::i18n::t_inferred(l, "Copy Blueprint Course settings", &[]));
            html.push_str(&format!(
                "      <div class=\"controls import-blueprint-settings\" style=\"margin-left: 2em; padding-bottom: 0.75em;\">\n        <label class=\"checkbox\">\n          <input type=\"checkbox\" name=\"settings[import_blueprint_settings]\">\n          {bp_lbl}\n        </label>\n      </div>\n"
            ));
        }
        let lbl_sel = escape_html(&crate::i18n::t(
            l,
            "courses.copy.select_specific_content",
            "Select specific content",
            &[],
        ));
        html.push_str(&format!(
            "      <div class=\"radio\">\n        <label>\n          <input type=\"radio\" name=\"selective_import\" value=true>\n          {lbl_sel}\n        </label>\n      </div>\n    </div>\n  </div>\n\n  <div class=\"control-group\">\n"
        ));
        if nq_migration {
            html.push_str("    <div class=\"controls\">\n      <div id=\"new_quizzes_migrate\"></div>\n    </div>\n");
        }
        let cancel_btn = escape_html(&crate::i18n::t(l, "buttons.cancel", "Cancel", &[]));
        let create_btn = escape_html(&crate::i18n::t(l, "courses.copy.buttons.create_course", "Create Course", &[]));
        html.push_str(&format!(
            "    <div id=\"date_shift\"></div>\n  </div>\n\n  <div class='form-actions'>\n    <a href=\"{base_url}/courses/{cid}/settings\" class=\"btn button-secondary\">{cancel_btn}</a>\n    <button type=\"submit\" class=\"btn btn-primary\">{create_btn}</button>\n  </div>\n\n</form>\n"
        ));
        (html, vec!["copy_warnings_modal", "copy_course"])
    };

    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "courses.copy.titles.copy_course", "Copy Course", &[])),
        crumbs: vec![Crumb::text(crate::i18n::t(l, "crumbs.copy_course", "Copy Course", &[]))],
        js_bundles,
        env,
        context_in_env: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

fn copy_verbose_datetime(dt: chrono::NaiveDateTime) -> String {
    let time = if dt.minute() == 0 {
        dt.format("%-l%P")
    } else {
        dt.format("%-l:%M%P")
    };
    format!("{} at {}", dt.format("%b %-d, %Y"), time.to_string().trim())
}

async fn course_copy_post_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    // `Account.find(params[:course][:account_id]) if params[:course][:account_id]`
    let initial_acct_id = match call.params.get("course[account_id]") {
        Some(raw) => crate::api::find::find_id(raw)?
            .ok_or_else(|| Fallback::not_found_at(ErrorAt::new("Course", course.id, None)))?,
        None => course.account_id,
    };
    let Some(initial_acct) = estore::account_by_id(pool, initial_acct_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, None)));
    };

    let mut accounts_scope = vec![
        AccountId(course.account_id),
        AccountId(course.root_account_id),
        AccountId(initial_acct.id),
        AccountId(initial_acct.root_account_id.filter(|&id| id != 0).unwrap_or(initial_acct.id)),
        AccountId(call.ctx.domain_root_account.id),
    ];

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: accounts_scope,
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read, can_read_admin, can_manage_course, can_initial_acct) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let a = p.account(AccountId(initial_acct.id));
            (
                p.grants(c, Some(UserId(me)), "read"),
                p.grants(c, Some(UserId(me)), "read_as_admin"),
                p.grants(c, Some(UserId(me)), "manage"),
                p.grants(a, Some(UserId(me)), "create_courses")
                    || p.grants(a, Some(UserId(me)), "manage_courses_admin"),
            )
        })
        .await?;
    if !can_read || !can_read_admin {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
    }

    // `account ||= @domain_root_account.manually_created_courses_account` (found or made).
    // write-safety: find-or-create; a later fallback's Rails rerun finds it
    let target_acct_id = if can_initial_acct {
        initial_acct.id
    } else {
        let mcc = super::manually_created_courses_account(pool, call.ctx.domain_root_account.id, call.ctx.clock.now_naive()).await?;
        let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(mcc)], ..Default::default() };
        perm = Perm::load(&call, &scope).await.map_err(Fallback::after_write)?;
        mcc
    };
    let (can_create_courses, can_manage_courses_admin) = perm
        .ask(|p| {
            let a = p.account(AccountId(target_acct_id));
            (
                p.grants(a, Some(UserId(me)), "create_courses"),
                p.grants(a, Some(UserId(me)), "manage_courses_admin"),
            )
        })
        .await?;
    if !can_create_courses {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
    }
    let target_acct = estore::account_by_id(pool, target_acct_id)
        .await?
        .ok_or_else(|| Fallback::after_write("copy_course target account missing"))?;

    // `@course[field] = Time.zone.parse(timestamp)`, an ArgumentError ignored
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();
    let parse = |name: &str| match call.params.get(name) {
        Some(raw) => crate::time_parse::zone_parse(&zone, raw, now).ok().flatten(),
        None => None,
    };
    let start_at = parse("course[start_at]");
    let conclude_at = parse("course[conclude_at]");
    // `set_date_shift_options(params[:date_shift_options])`, after `adjust_dates`
    // sets its operation to "1": `opts.slice(...)` (argument order) when it
    // shifts or removes dates
    let mut shift: Vec<(String, RubyValue)> = Vec::new();
    for key in ["shift_dates", "remove_dates", "old_start_date", "old_end_date", "new_start_date", "new_end_date", "day_substitutions", "time_zone"] {
        if let Some(v) = call.params.value(&format!("date_shift_options[{key}]")) {
            // `to_unsafe_h`: nested hashes become indifferent too
            shift.push((key.to_string(), indifferent(crate::routes::migrations::param_to_ruby_value(v))));
        }
    }
    let mut missing_shift_options = false;
    if call.params.get("adjust_dates[enabled]").is_some_and(param_truthy) {
        if !call.params.has("date_shift_options") && shift.is_empty() {
            // `params[:date_shift_options][...] = "1"` on nil, after the
            // course and its teacher enrollment were saved
            missing_shift_options = true;
        }
        if let Some(op) = call.params.get("adjust_dates[operation]").filter(|o| matches!(*o, "shift_dates" | "remove_dates")) {
            match shift.iter_mut().find(|(k, _)| k == op) {
                Some(entry) => entry.1 = RubyValue::Str("1".into()),
                None => {
                    shift.push((op.to_string(), RubyValue::Str("1".into())));
                    let order = ["shift_dates", "remove_dates"];
                    shift.sort_by_key(|(k, _)| order.iter().position(|o| o == k).unwrap_or(order.len()));
                }
            }
        }
    }
    let truthy = |k: &str| shift.iter().any(|(key, v)| key == k && matches!(v, RubyValue::Str(t) if param_truthy(t)));
    let invalid_shift = truthy("shift_dates") && truthy("remove_dates");
    let date_shift = (truthy("shift_dates") || truthy("remove_dates")).then(|| {
        RubyValue::HashWithIndifferentAccess(shift.iter().map(|(k, v)| (RubyValue::Str(k.clone()), v.clone())).collect())
    });

    let target_root_id = target_acct
        .root_account_id
        .filter(|&id| id != 0)
        .unwrap_or(target_acct.id);
    let mut enrollment_term_id: Option<i64> = None;
    if can_manage_courses_admin {
        // `.presence`: a blank string counts as absent
        let present = |s: &&str| !s.chars().all(char::is_whitespace);
        let raw_term = call
            .params
            .get("course[term_id]")
            .filter(present)
            .or_else(|| call.params.get("course[enrollment_term_id]").filter(present));
        // `enrollment_terms.where(id:)` casts the raw id
        if let Some(tid) = raw_term.and_then(crate::api::find::where_id) {
            if estore::term_by_id(pool, target_root_id, tid).await?.is_some() {
                enrollment_term_id = Some(tid);
            }
        }
    }
    if enrollment_term_id.is_none()
        && can_manage_course
        && !course.restrict_enrollments_to_course_dates.unwrap_or(false)
    {
        enrollment_term_id = Some(course.enrollment_term_id);
    }
    let term_id = match enrollment_term_id {
        Some(tid) => tid,
        None => estore::ensure_default_term_id(pool, target_root_id, call.ctx.clock.now_naive()).await?,
    };

    // `Course#assert_defaults`
    let name = call
        .params
        .get("course[name]")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Unnamed Course")
        .replace('\r', "");
    let course_code = match call.params.get("course[course_code]").filter(|s| !s.is_empty()) {
        Some(code) => code.to_string(),
        // the name's first word and its first later word with a digit
        None => {
            let words: Vec<&str> = name.split(char::is_whitespace).collect();
            let digit = words.iter().skip(1).find(|w| w.chars().any(|c| c.is_ascii_digit()));
            words.first().into_iter().chain(digit).copied().collect::<Vec<_>>().join(" ")
        }
    };
    // `set_sis_stickiness` on the create: the sticky fields it assigned
    let mut stuck = vec!["account_id", "course_code", "enrollment_term_id", "name", "workflow_state"];
    if start_at.is_some() {
        stuck.push("start_at");
    }
    if conclude_at.is_some() {
        stuck.push("conclude_at");
    }
    stuck.sort_unstable();
    let stuck = stuck.join(",");

    let chain = cdb::account_chain(pool, target_acct.id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let target_root_settings = chain.last().and_then(|a| a.settings.as_deref());
    let teacher_role_id = cdb::built_in_role_id(pool, "TeacherEnrollment", target_root_id)
        .await?
        // a root account always has its built-in roles; without one `valid_role?` raises
        .ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'built_in?' for nil".into()))?;

    let src_abstract_id = sdb::course_abstract_course_id(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let course_uuid = random_uuid();
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let new_course_id = cdb::insert_course(
        &mut tx,
        &NewCourseRow {
            name: name.clone(),
            course_code: Some(course_code),
            account_id: target_acct.id,
            root_account_id: target_root_id,
            enrollment_term_id: term_id,
            workflow_state: "claimed".into(),
            uuid: course_uuid,
            grading_standard_id: None,
            grade_passback_setting: None,
            allow_student_forum_attachments: Some(false),
            allow_student_organized_groups: Some(true),
            allow_student_wiki_edits: Some(false),
            allow_wiki_comments: None,
            show_announcements_on_home_page: None,
            home_page_announcement_limit: None,
            homeroom_course: false,
            sync_enrollments_from_homeroom: false,
            homeroom_course_id: None,
            horizon_course: false,
            career_learning_library_only: false,
            template: false,
            is_public: None,
            open_enrollment: None,
            self_enrollment: None,
            self_enrollment_code: None,
            restrict_enrollments_to_course_dates: None,
            start_at,
            conclude_at,
            default_view: Some("modules".into()),
            syllabus_body: None,
            public_description: None,
            turnitin_comments: None,
            license: None,
            locale: None,
            time_zone: None,
            storage_quota: None,
            group_weighting_scheme: None,
            sis_source_id: None,
            integration_id: None,
            indexed: None,
            default_wiki_editing_roles: None,
            show_public_context_messages: None,
            settings_yaml: None,
            now,
        },
    )
    .await
    .map_err(Fallback::after_write)?;

    if let Some(abs_id) = src_abstract_id {
        sdb::set_course_abstract_course_id(&mut tx, new_course_id, abs_id)
            .await
            .map_err(Fallback::after_write)?;
    }

    cdb::insert_course_account_associations(&mut tx, new_course_id, None, target_root_id, &chain_ids, now)
        .await
        .map_err(Fallback::after_write)?;
    cdb::upsert_course_post_policy_with_root(&mut tx, new_course_id, target_root_id, false, now)
        .await
        .map_err(Fallback::after_write)?;
    cdb::set_course_stuck_sis_fields(&mut tx, new_course_id, &stuck)
        .await
        .map_err(Fallback::after_write)?;

    let sec_id = cdb::find_or_create_default_section(&mut tx, new_course_id, target_root_id, &name, now)
        .await
        .map_err(Fallback::after_write)?;
    cdb::insert_course_account_associations(
        &mut tx,
        new_course_id,
        Some(sec_id),
        target_root_id,
        &chain_ids,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    let enr_uuid = random_uuid();
    let enrollment_id = cdb::enroll_teacher_in_new_course(
        &mut tx,
        me,
        new_course_id,
        sec_id,
        target_root_id,
        teacher_role_id,
        &enr_uuid,
        &chain_ids,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    // the enrollment's `recalculate_enrollment_state` saves its state again
    cdb::bump_enrollment_state_lock_version(&mut tx, enrollment_id)
        .await
        .map_err(Fallback::after_write)?;
    cdb::touch_user(&mut tx, me, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(crate::api::Fallback::after_write)?;
    if missing_shift_options {
        crate::after_write::note_committed_page(&call.ctx);
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method '[]=' for nil".into(),
        }));
    }

    let selective = call.params.get("selective_import").is_some_and(param_truthy);
    // `save` fails validation after creating the course and teacher.
    // Only the non-selective branch queues the unsaved migration (save!).
    if invalid_shift {
        if !selective {
            crate::after_write::note_committed_page(&call.ctx);
            crate::after_write::note_error_at(ErrorAt::new("Course", course.id, None));
            // write-safety: the page rescue renders the 422 locally.
            return Err(Fallback::RECORD_INVALID);
        }
        return Ok(crate::redirect::found(&format!("{}/courses/{new_course_id}/content_migrations", call.origin)));
    }
    // `initiated_source:` goes in with `build`, before the other settings
    let mut ms_entries = vec![
        (RubyValue::Str("initiated_source".into()), RubyValue::Symbol("manual".into())),
        (RubyValue::Str("source_course_id".into()), RubyValue::Int(course.id)),
    ];
    if call
        .params
        .get("settings[import_quizzes_next]")
        .is_some_and(|s| !s.is_empty())
    {
        ms_entries.push((RubyValue::Str("import_quizzes_next".into()), RubyValue::Bool(true)));
    }
    if call
        .params
        .get("settings[import_blueprint_settings]")
        .is_some_and(|s| !s.is_empty())
    {
        ms_entries.push((
            RubyValue::Str("import_blueprint_settings".into()),
            RubyValue::Bool(true),
        ));
    }

    if let Some(ds) = date_shift {
        ms_entries.push((RubyValue::Str("date_shift_options".into()), ds));
    }
    let cm_wf = if selective {
        ms_entries.push((RubyValue::Str("import_immediately".into()), RubyValue::Bool(false)));
        "exported"
    } else {
        ms_entries.push((RubyValue::Str("import_immediately".into()), RubyValue::Bool(true)));
        // hashes stored in `migration_settings` become indifferent
        ms_entries.push((
            RubyValue::Str("copy_options".into()),
            RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("everything".into()), RubyValue::Bool(true))]),
        ));
        ms_entries.push((
            RubyValue::Str("migration_ids_to_import".into()),
            RubyValue::HashWithIndifferentAccess(vec![(
                RubyValue::Str("copy".into()),
                RubyValue::HashWithIndifferentAccess(vec![(RubyValue::Str("everything".into()), RubyValue::Bool(true))]),
            )]),
        ));
        "importing"
    };
    let ms_yaml = crate::routes::migrations::encode_hwia(ms_entries);
    let mut cm_row = mdb::insert_content_migration(
        pool,
        &NewContentMigration {
            context_type: "Course",
            context_id: new_course_id,
            user_id: Some(me),
            workflow_state: cm_wf,
            migration_type: "course_copy_importer",
            migration_settings: Some(&ms_yaml),
            source_course_id: Some(course.id),
            root_account_id: target_root_id,
            started_at: None,
            finished_at: None,
            now,
        },
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    if !selective {
        let Some(plugin) = crate::routes::migrations::find_migration_plugin("course_copy_importer") else {
            return Err(crate::api::Fallback::AFTER_WRITE);
        };
        crate::routes::migrations::queue_content_migration(
            &call,
            &mut cm_row,
            plugin,
            target_root_settings,
        )
        .await?;
    }

    Ok(crate::redirect::found(&format!(
        "{}/courses/{new_course_id}/content_migrations",
        call.origin
    )))
}

// ============================================================================
// GET /courses/:course_id/users/:id (`context#roster_user`)
// ============================================================================

async fn roster_user_page(
    req: Req,
    raw_course: String,
    raw_id: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let raw_id = crate::api::format::split(&raw_id)?.0.to_string();
    let cid = match super::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if req.ctx.login.is_none() {
        if crate::page::page_suffix(&req.path).is_some() {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        // Public course access does not confer read_roster.
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie);
    }
    let shell = Shell::load(&req).await?;
    // `get_context` finds the course under any root account; the page reads
    // `@domain_root_account` and the course's own root only where Rails does.
    let ctx = CourseShell::load_any_root(&req, &shell, cid, super::roster_user::RIGHTS).await?;
    if !ctx.can("read_roster") {
        crate::page::html_denial(&req)?;
        // `authorized_action(@context, @current_user, :read_roster)`, before any `js_env`
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { js_env_from_view: true, ..Default::default() },
        )
        .await;
    }
    // `raise ActiveRecord::RecordNotFound unless Api::ID_REGEX.match?(params[:id])`
    if raw_id.is_empty() || raw_id.len() > 19 || !raw_id.bytes().all(|b| b.is_ascii_digit()) {
        let student_view_button = ctx.can("use_student_view").then(|| format!("/courses/{cid}/student_view/1"));
        return crate::page::error_pages::render_not_found(
            &req,
            Some(&shell),
            &headers,
            crate::page::error_pages::NotFound {
                layout: Some(Box::new(move |p| {
                    let mut p = ctx.page(p);
                    p.student_view_button = student_view_button;
                    p
                })),
                ..Default::default()
            },
        )
        .await;
    }
    // `where(user_id:)`: an id on another shard matches no enrollment, and
    // one past i64 raises `ActiveModel::RangeError`
    // (after `get_context`: the 500 page is in the course)
    crate::after_write::note_error_at(ErrorAt { student_view: true, ..ErrorAt::new("Course", cid, None) });
    let uid = crate::api::find::plain_id(&raw_id)?.unwrap_or(crate::api::find::NO_ROW);
    crate::after_write::take_error_at();
    super::roster_user::page(req, shell, ctx, uid, &headers).await
}

// ============================================================================
// DELETE /courses/:course_id/unenroll/:id (`courses#unenroll_user`)
// DELETE /courses/:course_id/conclude_user/:id (`courses#conclude_user`)
// POST /courses/:course_id/unconclude_user/:id (`courses#unconclude_user`)
// ============================================================================

/// The user actions' JSON outside `/api`: `cache_buster`, and no
/// `WWW-Authenticate` on a 401.
fn user_action_response(out: Outcome, xhr: bool) -> Outcome {
    Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, super::non_api_json(out)?))
}

async fn unenroll_user_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
    xhr: bool,
) -> Outcome {
    user_action_response(unenroll_user_inner(call, raw_course, raw_id, lang).await, xhr)
}

async fn unenroll_user_inner(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let clean_id = strip_json(&raw_id);
    // `@context.enrollments.find(params[:id])`
    let Some(eid) = crate::api::find::find_id(clean_id)? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, None)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(enr) = cdb::course_enrollment_by_id(pool, course.id, eid).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, None)));
    };

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_delete = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            if enr.r#type == "StudentViewEnrollment" {
                return p.grants(c, Some(UserId(me)), "use_student_view");
            }
            let granular_right = match enr.r#type.as_str() {
                "StudentEnrollment" => "remove_student_from_course",
                "TeacherEnrollment" => "remove_teacher_from_course",
                "TaEnrollment" => "remove_ta_from_course",
                "DesignerEnrollment" => "remove_designer_from_course",
                "ObserverEnrollment" => "remove_observer_from_course",
                _ => "allow_course_admin_actions",
            };
            let ok = p.grants(c, Some(UserId(me)), granular_right);
            if !ok {
                return false;
            }
            enr.user_id != me
                || p.grants(p.account(AccountId(course.account_id)), Some(UserId(me)), "allow_course_admin_actions")
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }
    let Some(e_row) = estore::enrollment_in_course(pool, course.id, eid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if e_row.sis_batch_id.is_some() {
        let can_sis = perm
            .ask(|p| {
                let c = &p.facts.courses[&CourseId(course.id)];
                p.grants(c, Some(UserId(me)), "manage_account_settings")
                    || p.grants(c, Some(UserId(me)), "manage_sis")
            })
            .await?;
        if !can_sis {
            let full = sdb::load_ar_enrollment(pool, eid).await?;
            return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, ar_enrollment_json(&full, &crate::time_parse::request_zone(&call.ctx).await?))));
        }
    }
    // `@enrollment.destroy` and its callbacks
    let course_row = estore::course_by_id(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let event = crate::routes::enrollments::callbacks::Event::Destroy;
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    crate::routes::enrollments::callbacks::transition(pool, &course_row, &e_row, event, &zone, call.ctx.clock.now_naive()).await?;

    let full = sdb::load_ar_enrollment(pool, eid).await.map_err(Fallback::after_write)?;
    Ok(call.json(ar_enrollment_json(&full, &zone)))
}

async fn conclude_user_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    is_conclude: bool,
    lang: Option<String>,
    xhr: bool,
) -> Outcome {
    user_action_response(conclude_user_inner(call, raw_course, raw_id, is_conclude, lang).await, xhr)
}

async fn conclude_user_inner(
    call: Call,
    raw_course: String,
    raw_id: String,
    is_conclude: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let clean_id = strip_json(&raw_id);
    // `@context.enrollments.find(params[:id])`
    let Some(eid) = crate::api::find::find_id(clean_id)? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, None)));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(enr) = cdb::course_enrollment_by_id(pool, course.id, eid).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course.id, None)));
    };

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_act = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (enr.r#type == "StudentEnrollment" && p.grants(c, Some(UserId(me)), "manage_students"))
                || p.grants(c, Some(UserId(me)), "allow_course_admin_actions")
        })
        .await?;
    if !can_act {
        return Ok(unauthorized(&call));
    }
    let Some(e_row) = estore::enrollment_in_course(pool, course.id, eid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `@enrollment.conclude` / `unconclude` and their callbacks
    use crate::routes::enrollments::callbacks::{Event, transition};
    let course_row = estore::course_by_id(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let event = if is_conclude { Event::Conclude } else { Event::Unconclude };
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    transition(pool, &course_row, &e_row, event, &zone, call.ctx.clock.now_naive()).await?;

    let full = sdb::load_ar_enrollment(pool, eid).await.map_err(Fallback::after_write)?;
    Ok(call.json(ar_enrollment_json(&full, &zone)))
}

// ============================================================================
// POST /courses/:course_id/enroll_users (`courses#enroll_users`)
// ============================================================================

async fn enroll_users_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let param_type = call.params.get("enrollment_type").unwrap_or("StudentEnrollment");
    let chain = estore::account_chain_ids(pool, course.account_id).await?;
    // Role.get_role_by_id accepts ID_REGEX. A miss, even with an explicit
    // role_id, retries the legacy enrollment_type as a role name.
    let by_id = if let Some(raw) = call.params.get("role_id")
        && raw.len() <= 19 && raw.bytes().all(|b| b.is_ascii_digit())
        && let Some(id) = crate::api::find::where_id(raw)
    {
        estore::role_by_id(pool, id).await?.filter(|r| {
            r.workflow_state == "built_in" || r.account_id.is_some_and(|a| chain.contains(&a))
        })
    } else {
        None
    };
    let role = match by_id {
        Some(role) => role,
        None => {
            let Some(role) = crate::routes::enrollments::api::find_course_role_by_name(
                pool, course.root_account_id, &chain, param_type,
            ).await? else {
                return Ok(enroll_users_error("Could not find role"));
            };
            role
        }
    };
    let enrollment_type = role.base_role_type.as_str();
    let right = match enrollment_type {
        "StudentEnrollment" => "add_student_to_course",
        "TeacherEnrollment" => "add_teacher_to_course",
        "TaEnrollment" => "add_ta_to_course",
        "DesignerEnrollment" => "add_designer_to_course",
        "ObserverEnrollment" => "add_observer_to_course",
        _ => return Ok(enroll_users_error("Could not find role")),
    };
    if role.workflow_state == "inactive" {
        return Ok(enroll_users_error(&format!("Can't add users for non-active role: '{}'", role.name)));
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    // `params[:course_section_id] ||= @context.default_section.id`, before
    // the permission check
    if call.params.value("course_section_id").is_none_or(|p| matches!(p, crate::api::Param::Null)) {
        ensure_default_section(&call, course.id).await?;
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
        .await?;
    // `can_create_enrollment_for?`
    let blocked = course.template
        || (matches!(enrollment_type, "StudentEnrollment" | "ObserverEnrollment")
            && estore::is_master_course(pool, course.id).await?);
    if !allowed || blocked {
        return Ok(unauthorized(&call));
    }
    enroll_users_create(&call, course.id, &role).await
}

/// Rails sends pre-encoded string arguments to `render json:` verbatim.
fn enroll_users_error(body: &str) -> Response {
    use axum::response::IntoResponse;
    (StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, crate::api::json::CONTENT_TYPE)], body.to_owned())
        .into_response()
}

/// `CanvasSlug.generate_securish_uuid`: the 40-character `Enrollment#uuid`.
fn securish_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    getrandom::fill(&mut buf).unwrap_or_default();
    buf.iter().map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char).collect()
}

/// `EnrollmentsFromUserList.process` over `user_tokens`, for new
/// enrollments with no side effects (the enrollments API's create domain),
/// and its JSON.
async fn enroll_users_create(call: &Call, course_id: i64, role: &estore::RoleRow) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let kind = role.base_role_type.as_str();
    let course = estore::course_by_id(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let now = call.ctx.clock.now_naive();
    let term = estore::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
    if canvas_db::notify_store::course_concluded(pool, course_id, now).await? {
        return Ok(enroll_users_error(""));
    }
    // the section: an active one by id, else the default
    let section = match call.params.get("course_section_id").and_then(|s| s.parse::<i64>().ok()) {
        Some(id) => estore::section_by_id(pool, id).await?.filter(|s| s.course_id == course.id && s.workflow_state == "active"),
        None => None,
    };
    let sec = match section {
        Some(s) => s,
        None => ensure_default_section(call, course.id).await?,
    };
    let limit_priv = call.params.boolean("limit_privileges_to_course_section");
    // `Array(params[:user_tokens])`, else `UserList#users`
    let (mut ids, list) = if let Some(t) = call.params.get("user_tokens") {
        (tokens_to_user_ids(pool, &[t]).await?, None)
    } else if call.params.has("user_tokens") {
        (tokens_to_user_ids(pool, &call.params.list("user_tokens")).await?, None)
    } else if call.params.get("user_list").is_none_or(|s| s.trim().is_empty()) {
        (Vec::new(), None)
    } else {
        resolve_user_list(call, &course).await?
    };
    if let Some(list) = &list {
        ids.extend(create_user_list_users(call, course.root_account_id, list, kind).await?);
    }
    let users: Vec<_> = cdb::enroll_users_users(pool, &ids).await.map_err(Fallback::after_write)?;
    // per user: an unchanged active enrollment in the section is returned
    // as is (`e.changed?` is false, so nothing saves); others get a new one
    let mut reused: std::collections::HashMap<i64, cdb::ReusableEnrollmentRow> = std::collections::HashMap::new();
    // a student view user's new enrollment fails `not_student_view` and
    // isn't saved: it is returned with no id
    let mut unsaved: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for u in &users {
        if let Some(e) = cdb::enroll_user_reusable(pool, course.id, sec.id, u.id, kind, role.id).await.map_err(Fallback::after_write)? {
            reused.insert(u.id, e);
        } else if canvas_policy::facts::Settings::parse(u.preferences.as_deref()).truthy("fake_student") {
            unsaved.insert(u.id);
        }
    }

    // `Course#enroll_user`'s state
    let available = course.workflow_state == "available";
    let is_admin = matches!(kind, "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
    let overrides = estore::term_overrides(pool, &[course.enrollment_term_id]).await.map_err(Fallback::after_write)?;
    let chain = estore::account_chain_ids(pool, course.account_id).await.map_err(Fallback::after_write)?;
    // each save broadcasts (`EnrollmentsFromUserList` doesn't pass
    // `no_notify`); plan them all before the first write
    let mut broadcasts: std::collections::HashMap<i64, crate::notifications_enrollment::EnrollmentBroadcast> =
        std::collections::HashMap::new();
    if !users.is_empty() && estore::enrollment_notifications_exist(pool).await? {
        // `claim` runs after the first admin's save, so later saves see a claimed course
        let mut course_created = course.workflow_state == "created";
        for u in users.iter().filter(|u| !unsaved.contains(&u.id)) {
            let state = if kind == "ObserverEnrollment" && u.workflow_state == "registered" {
                "active"
            } else if available || is_admin {
                "invited"
            } else {
                "creation_pending"
            };
            let (was, wf) = match reused.get(&u.id) {
                Some(e) => {
                    let mut wf = e.workflow_state.clone();
                    if e.workflow_state != "active" && (matches!(wf.as_str(), "completed" | "rejected" | "deleted") || wf != state) {
                        wf = state.to_string();
                    }
                    let changed = wf != e.workflow_state
                        || e.limit_privileges_to_course_section != limit_priv
                        || e.has_reset_fields
                        || e.course_id != course.id;
                    if !changed {
                        continue;
                    }
                    (Some(e.workflow_state.as_str()), wf)
                }
                None => (None, state.to_string()),
            };
            let (es, _, _) = crate::routes::enrollments::compute_enrollment_state(
                &wf, kind, None, None, &course, &sec, term.as_ref(), &overrides, now,
            );
            let save = crate::notifications_enrollment::EnrollmentSave {
                user_id: u.id,
                user_registered: u.workflow_state == "registered",
                kind,
                self_enrolled: false,
                course_id: course.id,
                course_created,
                root_account_id: course.root_account_id,
                section_id: sec.id,
                new_record: was.is_none(),
                was,
                state: &wf,
                effective: &es,
                re_send: false,
            };
            let mut b = crate::notifications_enrollment::EnrollmentBroadcast::default();
            b.plan(&call.ctx, &save).await.map_err(Fallback::after_write)?;
            if !b.is_empty() {
                broadcasts.insert(u.id, b);
            }
            if was.is_none() && is_admin {
                course_created = false;
            }
        }
    }
    // (enrollment id, workflow_state before the save (None for a new one), state, user)
    let mut created: Vec<(Option<i64>, Option<String>, String, &cdb::EnrollUsersUserRow)> = Vec::new();
    let mut already: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut touch: Vec<i64> = Vec::new();
    // reused enrollments moved from a cross-listed section's course
    let mut moved: Vec<i64> = Vec::new();
    let mut claim = false;
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let w = async {
        for u in &users {
            let state = if kind == "ObserverEnrollment" && u.workflow_state == "registered" {
                "active"
            } else if available || is_admin {
                "invited"
            } else {
                "creation_pending"
            };
            claim |= course.workflow_state == "created" && is_admin;
            if unsaved.contains(&u.id) {
                touch.push(u.id);
                created.push((None, None, state.to_string(), u));
                continue;
            }
            if let Some(e) = reused.get(&u.id) {
                // `Course#enroll_user` on a found enrollment: a non-active one is
                // `already_enrolled` and moves to the desired state; the reset
                // columns and `limit_privileges` apply either way
                let mut wf = e.workflow_state.clone();
                if e.workflow_state != "active" {
                    already.insert(e.id);
                    if matches!(wf.as_str(), "completed" | "rejected" | "deleted") || wf != state {
                        wf = state.to_string();
                    }
                }
                let cross = e.course_id != course.id;
                let changed = wf != e.workflow_state
                    || e.limit_privileges_to_course_section != limit_priv
                    || e.has_reset_fields
                    || cross;
                if changed {
                    let clear_sis = e.workflow_state == "deleted";
                    estore::update_enrollment_reused(
                        &mut *tx, e.id, course.id, e.course_section_id, &wf, limit_priv, None, None, None, None, None, clear_sis, now,
                    )
                    .await?;
                    if e.has_sis_pseudonym {
                        cdb::clear_enrollment_sis_pseudonym(&mut tx, e.id).await?;
                    }
                    let (es, start, until) = crate::routes::enrollments::compute_enrollment_state(
                        &wf, kind, None, None, &course, &sec, term.as_ref(), &overrides, now,
                    );
                    estore::upsert_enrollment_state(&mut *tx, e.id, course.root_account_id, &es, start, until, false, now).await?;
                    if cross {
                        moved.push(u.id);
                    } else {
                        estore::ensure_user_account_associations(&mut *tx, u.id, &chain, course.root_account_id, now).await?;
                    }
                    // `need_touch_user`
                    touch.push(u.id);
                    created.push((Some(e.id), Some(e.workflow_state.clone()), wf, u));
                } else {
                    created.push((Some(e.id), Some(wf.clone()), wf, u));
                }
                continue;
            }
            touch.push(u.id);
            let uuid = securish_uuid();
            let id = estore::insert_enrollment(
                &mut *tx,
                &estore::NewEnrollment {
                    user_id: u.id,
                    course_id: course.id,
                    kind,
                    uuid: &uuid,
                    workflow_state: state,
                    course_section_id: sec.id,
                    root_account_id: course.root_account_id,
                    role_id: role.id,
                    associated_user_id: None,
                    self_enrolled: None,
                    limit_privileges_to_course_section: limit_priv,
                    start_at: None,
                    end_at: None,
                    temporary_enrollment_source_user_id: None,
                    temporary_enrollment_pairing_id: None,
                },
                now,
            )
            .await?;
            let (es, start, until) = crate::routes::enrollments::compute_enrollment_state(
                state, kind, None, None, &course, &sec, term.as_ref(), &overrides, now,
            );
            let new_state = canvas_db::enrollment_state_rows::NewState {
                state: &es,
                state_started_at: start,
                state_valid_until: until,
                restricted_access: false,
                access_is_current: true,
            };
            if !canvas_db::enrollment_state_rows::create_state(&mut *tx, id, &new_state, now).await? {
                return Err(Fallback::AFTER_WRITE);
            }
            if canvas_policy::facts::Settings::parse(u.preferences.as_deref()).truthy("fake_student") {
                // `update_user_account_associations_if_necessary` skips a fake student
            } else if u.workflow_state != "creation_pending" {
                estore::ensure_user_account_associations(&mut *tx, u.id, &chain, course.root_account_id, now).await?;
            }
            created.push((Some(id), None, state.to_string(), u));
        }
        if claim {
            estore::claim_course(&mut *tx, course.id, now).await?;
        }
        Ok::<_, Fallback>(())
    };
    w.await.map_err(Fallback::after_write)?;
    let mut gained: Vec<(i64, usize)> = Vec::new();
    for &uid in &moved {
        // `update_account_associations_later` (inline outside production)
        let g = canvas_db::courses_rows::sync_user_account_associations(&mut tx, uid, false, now)
            .await
            .map_err(Fallback::after_write)?;
        gained.push((uid, g));
    }
    tx.commit().await.map_err(Fallback::after_write)?;
    let after = async {
        for (uid, g) in gained {
            crate::routes::users::sync_new_roots_at(pool, now, uid, g).await?;
        }
        // the save callbacks that write elsewhere (linked observers, scores,
        // favorites, conferences, module progressions, paces); the due date
        // recompute is suspended and runs once below
        for (id, was, state, u) in &created {
            if let Some(id) = id
                && was.as_deref() != Some(state.as_str())
            {
                crate::routes::enrollments::callbacks::after_enrollment_saved_opts(pool, &course, *id, was.as_deref(), false, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            // the save's broadcast
            if let (Some(id), Some(b)) = (id, broadcasts.remove(&u.id)) {
                b.send(&call.ctx, *id).await?;
            }
        }
        // `SubmissionLifecycleManager.recompute_users_for_course(update_grades: true)`
        // for every returned enrollment's user; a course without assignments returns early
        if !created.is_empty() {
            let aids = cdb::course_active_assignment_ids(pool, course.id).await?;
            let uids: Vec<i64> = created.iter().map(|(_, _, _, u)| u.id).collect();
            canvas_db::modules_rows::recompute_slm_for_users_with_grades(pool, course.id, course.root_account_id, &aids, &uids, now)
                .await?;
        }
        // `need_touch_user`: the users whose enrollment saved, and their
        // observers, are touched last
        let mut conn = pool.acquire().await?;
        for uid in &touch {
            estore::touch_user(&mut conn, *uid, now).await?;
        }
        cdb::touch_observers_of(&mut conn, &touch, now).await?;
        Ok::<_, Fallback>(())
    };
    after.await.map_err(Fallback::after_write)?;

    let list: Vec<Value> = created
        .into_iter()
        .map(|(id, _, state, u)| {
            json!({"enrollment": {
                "associated_user_id": null,
                "communication_channel_id": u.cc_id,
                "email": u.email,
                "id": id,
                "name": u.sortable_name.clone().or_else(|| u.name.clone()),
                "pseudonym_id": u.pseudonym_id,
                "section": sec.name,
                "short_name": u.short_name.clone().or_else(|| u.name.clone()),
                "type": kind,
                "user_id": u.id,
                "workflow_state": state,
                "role_id": role.id,
                "already_enrolled": if id.is_some_and(|i| already.contains(&i)) { json!(true) } else { Value::Null },
            }})
        })
        .collect();
    Ok(call.json(Value::Array(list)))
}

/// `User.from_tokens`: `"#{id}_#{sha256(uuid)}"`, in id order.
async fn tokens_to_user_ids(pool: &canvas_db::PgPool, tokens: &[&str]) -> Result<Vec<i64>, Fallback> {
    let mut wanted = indexmap::IndexMap::new();
    let shard = canvas_db::default_shard_id(pool).await?;
    for token in tokens {
        let mut parts = token.split('_');
        let Some(id) = parts.next().and_then(canvas_core::id::GlobalId::parse) else { continue };
        // Shard.relative_id_for and then id_token_map[id] = token.
        let relative = if id.shard() == shard { id.local() } else { id.0 };
        wanted.insert(relative, parts.next().unwrap_or_default().to_string());
    }
    let ids: Vec<i64> = wanted.keys().copied().collect();
    // `User.where(id:)` has no ORDER BY; a primary-key IN list comes back in
    // id order from both the index scan and the bitmap scan of fresh rows
    Ok(cdb::enroll_users_users(pool, &ids)
        .await?
        .into_iter()
        .filter(|u| {
            use sha2::Digest;
            let h: String = sha2::Sha256::digest(u.uuid.as_deref().unwrap_or("").as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            wanted.get(&u.id).map(String::as_str) == Some(h.as_str())
        })
        .map(|u| u.id)
        .collect())
}

/// `UserList.new(params[:user_list], root_account:, search_method:
/// @context.user_list_search_mode_for(@current_user), current_user:)`, and
/// the ids of the users it found (`User.where(id:)`, in id order).
async fn resolve_user_list(
    call: &Call,
    course: &estore::CourseRow,
) -> Result<(Vec<i64>, Option<crate::routes::users::user_list_v1::UserList>), Fallback> {
    use crate::routes::users::user_list_v1;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id).ok_or(Fallback::NOT_FOUND)?;
    let root_id = course.root_account_id;
    // `all_account_ids`: the root, then site admin for a user with a login there
    let mut searchable = vec![root_id];
    if let Some(sa) = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id)
        && sa != root_id
        && cdb::user_has_active_pseudonym_in(pool, me, sa).await?
    {
        searchable.push(sa);
    }
    let mode = crate::routes::users::profile_api::user_list_search_mode(call, root_id, me, true).await?;
    let unretired = crate::routes::courses::settings::flag_enabled(
        call,
        ContextRef::Account(root_id),
        "allow_unconfirmed_users_in_user_list",
    )
    .await?;
    let list = user_list_v1::resolve_in(pool, root_id, &searchable, mode, unretired, call.params.value("user_list")).await?;
    let existing: Vec<i64> = list.addresses.iter().filter_map(|a| a.user_id).collect();
    let mut ids = estore::users_existing(pool, &existing).await?;
    ids.sort_unstable();
    Ok((ids, Some(list)))
}

/// `UserList#users`' new users: a `creation_pending` user with an email
/// channel per address no user matched, in address order.
async fn create_user_list_users(
    call: &Call,
    root_id: i64,
    list: &crate::routes::users::user_list_v1::UserList,
    kind: &str,
) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // `User.initial_enrollment_type_from_text`
    let initial = match kind.to_ascii_lowercase().replacen("viewenrollment", "", 1).replacen("enrollment", "", 1).as_str() {
        t @ ("student" | "teacher" | "ta" | "observer") => Some(t.to_string()),
        _ => None,
    };
    let mut ids = Vec::new();
    for target in list.addresses.iter().filter(|t| t.user_id.is_none()) {
        let (name, sortable) = crate::routes::accounts::admins::user_list_user_names(target).map_err(Fallback::after_write)?;
        let uid = canvas_db::users_rows::create_user_list_user(
            pool,
            root_id,
            &name,
            &sortable,
            &securish_uuid(),
            &canvas_db::submissions_grading::generate_uuid_v4(),
            &target.address,
            &crate::routes::auth::crypto::canvas_slug(None, 25),
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
        if let Some(t) = &initial {
            cdb::set_initial_enrollment_type(pool, uid, t).await.map_err(Fallback::after_write)?;
        }
        ids.push(uid);
    }
    Ok(ids)
}

/// `Course#default_section`: the default section, created when missing.
async fn ensure_default_section(call: &Call, course_id: i64) -> Result<estore::SectionRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if let Some(s) = estore::default_section(pool, course_id).await? {
        return Ok(s);
    }
    let course = estore::course_by_id(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    // write-safety: default section; Rails' rerun finds it
    Ok(estore::create_default_section(pool, &course, call.ctx.clock.now_naive()).await?)
}

// ============================================================================
// Student view / test student / enrollment_invitation
// ============================================================================

async fn student_view_role(pool: &canvas_db::PgPool, course: &cdb::CourseFull) -> Result<i64, Fallback> {
    cdb::built_in_role_id(pool, "StudentEnrollment", course.root_account_id).await?.ok_or_else(|| {
        crate::after_write::note_context("Course", course.id);
        crate::after_write::note_error_at(ErrorAt::new("Course", course.id, None));
        Fallback::nil_method("id")
    })
}

pub(crate) async fn ensure_test_student(
    call: &Call,
    course: &cdb::CourseFull,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    match cdb::existing_test_student_id(pool, course.id).await? {
        Some(id) => {
            sync_test_student_enrollments(call, course, id).await?;
            Ok(id)
        }
        // write-safety-reset: the sync above runs only for an existing student
        None => {
            let enc_key = call.ctx.app.encryption_keys.current();
            let sv_role_id = student_view_role(pool, course).await?;
            let active_secs = sdb::active_section_ids_scan_order(pool, course.id).await?;
            let u_uuid = random_uuid();
            let lti_id = random_uuid();
            let p_tok = random_uuid();
            let s_tok = random_uuid();
            let per_tok = random_uuid();
            let enr_uuids: Vec<String> = (0..active_secs.len().max(1)).map(|_| random_uuid()).collect();
            // write-safety: find-or-create test student; Rails' rerun finds it
            let new_id = sdb::create_test_student_for_course(
                pool,
                course.id,
                course.root_account_id,
                course.name.as_deref().unwrap_or(""),
                sv_role_id,
                &active_secs,
                enc_key,
                &u_uuid,
                &lti_id,
                &p_tok,
                &s_tok,
                &per_tok,
                &enr_uuids,
                now,
            )
            .await
            .map_err(crate::api::Fallback::after_write)?;
            // the new enrollment's `update_cached_due_dates` (after_commit)
            let ids = cdb::course_active_assignment_ids(pool, course.id).await?;
            canvas_db::modules_rows::recompute_slm_for_users(pool, course.id, course.root_account_id, &ids, &[new_id], now)
                .await?;
            Ok(new_id)
        }
    }
}

/// `Course#sync_enrollments(fake_student)`: an active StudentViewEnrollment
/// in every active section (the default one when there are none), then the
/// fake student's due dates.
async fn sync_test_student_enrollments(call: &Call, course: &cdb::CourseFull, fake: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let sv_role_id = student_view_role(pool, course).await?;
    let secs = sdb::active_section_ids_scan_order(pool, course.id).await?;
    let mut missing = Vec::new();
    let mut reused = Vec::new();
    for &sec in &secs {
        match cdb::enroll_user_reusable(pool, course.id, sec, fake, "StudentViewEnrollment", sv_role_id).await? {
            None => missing.push(sec),
            Some(e) if e.course_id != course.id || e.workflow_state != "active"
                || e.limit_privileges_to_course_section || e.has_reset_fields => reused.push(e),
            _ => {}
        }
    }
    if secs.is_empty() {
        // no active section: `default_section` makes one
        let mut conn = pool.acquire().await?;
        let name = course.name.as_deref().unwrap_or("");
        missing.push(cdb::find_or_create_default_section(&mut conn, course.id, course.root_account_id, name, now).await?);
    }
    if missing.is_empty() && reused.is_empty() {
        return Ok(());
    }
    let uuids: Vec<String> = missing.iter().map(|_| random_uuid()).collect();
    let uuid_refs: Vec<&str> = uuids.iter().map(String::as_str).collect();
    let crow = estore::course_by_id(pool, course.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut tx = pool.begin().await?;
    let states = estore::enrollment_states_for_display(pool, &reused.iter().map(|e| e.id).collect::<Vec<_>>()).await?;
    let new_ids =
        sdb::insert_test_student_enrollments(&mut tx, fake, course.id, course.root_account_id, sv_role_id, &missing, &uuid_refs, now)
            .await?;
    for e in &reused {
        estore::update_enrollment_reused(
            &mut tx, e.id, course.id, e.course_section_id, "active", false,
            None, None, None, None, None, e.workflow_state == "deleted", now,
        ).await?;
        if e.has_sis_pseudonym {
            cdb::clear_enrollment_sis_pseudonym(&mut tx, e.id).await?;
        }
        if !states.iter().any(|(id, state, _)| *id == e.id && state == "active") {
            estore::upsert_enrollment_state(&mut tx, e.id, course.root_account_id, "active", None, None, false, now).await?;
        }
    }
    if !new_ids.is_empty() {
        estore::touch_user(&mut tx, fake, now).await?;
    }
    tx.commit().await?;
    // each new enrollment's save callbacks, its due date recompute suspended
    for e in reused {
        crate::routes::enrollments::callbacks::after_enrollment_saved_opts(
            pool, &crow, e.id, Some(&e.workflow_state), false, now,
        ).await.map_err(Fallback::after_write)?;
    }
    for id in new_ids {
        crate::routes::enrollments::callbacks::after_enrollment_saved_opts(pool, &crow, id, None, false, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let ids = cdb::course_active_assignment_ids(pool, course.id).await.map_err(Fallback::after_write)?;
    canvas_db::modules_rows::recompute_slm_for_users(pool, course.id, course.root_account_id, &ids, &[fake], now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

async fn student_view_action(
    call: Call,
    raw_course: String,
    redirect_to_referer_path: Option<String>,
    headers: HeaderMap,
    lang: Option<String>,
    mut is_get: bool,
) -> Outcome {
    // Rack::MethodOverride on a POST: the masquerade bar's "Leave Student
    // View" link posts `_method=delete`, which Rails routes to
    // leave_student_view (only without `/:redirect_to_referer`), while "View
    // as Student" posts `_method=post`. GET and HEAD reach the GET route; the
    // other verbs match no route, and an unknown one stays a POST.
    if !is_get && let Some(m) = call.params.get("_method") {
        match m.to_ascii_uppercase().as_str() {
            "DELETE" if redirect_to_referer_path.is_none() => return leave_student_view_action(call, headers).await,
            "GET" | "HEAD" => is_get = true,
            "DELETE" | "PUT" | "PATCH" | "OPTIONS" | "LINK" | "UNLINK" => return Err(Fallback::NO_ROUTE),
            _ => {}
        }
    }
    english(&call, lang.as_deref()).await?;
    let wants_json = {
        let mut probe = Request::new(axum::body::Body::empty());
        *probe.headers_mut() = headers.clone();
        crate::routes::inbox::wants_json(&probe)
    };
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if call.ctx.login.is_none() {
        // `render_unauthorized_action` as JSON: `set_no_cache_headers`
        if wants_json {
            let mut res = call.error(crate::api::ApiError::Unauthenticated);
            let h = res.headers_mut();
            h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
            h.remove(header::PRAGMA);
            return Ok(res);
        }
        if !is_get {
            return Err(Fallback::LOGIN_REQUIRED);
        }
        return Ok(crate::routes::files::unauthorized_page_marker_tab(Some(("Course", course.id)), None, false));
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "use_student_view"))
        .await?;
    if !allowed {
        if wants_json {
            return Ok(super::unauthorized(&call));
        }
        if !is_get {
            return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
        }
        return Ok(crate::routes::files::unauthorized_page_marker_tab(Some(("Course", course.id)), None, false));
    }
    let fake_id = ensure_test_student(&call, &course).await?;
    let cookie_key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, &headers, now_ts);
    sess.set_i64("become_user_id", fake_id);
    sess.delete("masquerade_return_to");
    let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);

    let default_target = format!("{}/courses/{}", call.origin, course.id);
    let redir_param = redirect_to_referer_path
        .as_deref()
        .or_else(|| call.params.get("redirect_to_referer"));
    let use_referer = redir_param.is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "t" | "yes" | "y" | "on")
    });
    let target = if use_referer {
        headers
            .get(header::REFERER)
            .and_then(|v| v.to_str().ok())
            .and_then(|r| clean_return_to(r, &call.origin))
            .unwrap_or(default_target)
    } else {
        default_target
    };
    let mut res = crate::redirect::found(&target);
    res.headers_mut().append(header::SET_COOKIE, sess_cookie);
    Ok(res)
}

async fn leave_student_view_action(call: Call, headers: HeaderMap) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // no `get_context`: no `@context_enrollment` activity
    call.ctx.skip_context_enrollment();
    let cookie_key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, &headers, now_ts);
    sess.delete("become_user_id");
    let return_url = sess.get_str("masquerade_return_to");
    sess.delete("masquerade_return_to");
    let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);

    let referer = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok());
    let target = return_url
        .as_deref()
        .and_then(|u| clean_return_to(u, &call.origin))
        .or_else(|| referer.and_then(|r| clean_return_to(r, &call.origin)))
        .unwrap_or_else(|| format!("{}/", call.origin));
    let mut res = crate::redirect::found(&target);
    res.headers_mut().append(header::SET_COOKIE, sess_cookie);
    Ok(res)
}

async fn reset_test_student_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
    headers: HeaderMap,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let login = call.ctx.login.as_ref().expect("require_user");
    // `@current_user.fake_student?`, as this course's test student
    // (`@context.student_view_student` is the one destroyed)
    // not a fake student: the action does nothing, and the implicit render
    // of a non-GET request with no template is `head :no_content`
    if !crate::auth::is_fake_student(pool, login.user.id).await? {
        return Ok(axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT));
    }
    // logged in as the fake student itself: `authorized_action` for a nil
    // `@real_current_user` refuses
    let Some(real) = login.real.as_ref().map(|r| r.user.id) else {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
    };
    // `@context.student_view_student`: this course's test student, which
    // need not be the one masqueraded as
    // `authorized_action(@context, @real_current_user, :use_student_view)`
    let scope = GroupScope {
        users: vec![UserId(real)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(real)), "use_student_view"))
        .await?;
    if !allowed {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course.id, None)));
    }
    let fake = ensure_test_student(&call, &course).await?;
    let cookie_key = &call.ctx.app.cookie_key;
    let now = call.ctx.clock.now_naive();
    let pseudonym_ids = cdb::reset_test_student_destroy(pool, fake, now).await?;
    // `Pseudonym#audit_log_update` (no performing user here)
    if canvas_db::settings::get(pool, "pseudonym_auditor_killswitch").await?.as_deref() != Some("true") {
        let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "rust".to_string());
        for pseudonym_id in pseudonym_ids {
            canvas_db::auth_rows::insert_pseudonym_audit(
                pool,
                pseudonym_id,
                course.root_account_id,
                0,
                "deleted",
                &hostname,
                &std::process::id().to_string(),
                &random_uuid_v4(),
                None,
                now,
            )
            .await?;
        }
    }
    // `enter_student_view` with a new test student, after the notice
    let new_fake = ensure_test_student(&call, &course)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(cookie_key, &headers, now_ts);
    use crate::routes::auth::session_cookie::{SessionVal, marshal_hash};
    let notice = SessionVal::Str(
        b"The test student has been reset successfully.".to_vec(),
        canvas_core::marshal::Encoding::Utf8,
    );
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![("notice", notice)])),
        ]),
    );
    sess.set_i64("become_user_id", new_fake);
    sess.delete("masquerade_return_to");
    let mut res = crate::redirect::found(&format!("{}/courses/{}", call.origin, course.id));
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(cookie_key, now_ts));
    Ok(res)
}

/// A random version 4 uuid, as `SecureRandom.uuid`.
fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

async fn enrollment_invitation_action(
    call: Call,
    raw_course: String,
    headers: HeaderMap,
    _lang: Option<String>,
) -> Outcome {
    use super::invitation;
    let course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let lang = api::locale::settled_locale(&call, Some((course.locale.as_deref(), course.account_id))).await?;
    let locale = lang.as_deref().unwrap_or("en");
    let key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers_with_expiry(key, &headers, now_ts, call.ctx.session_expire_after);
    let invitation = call.params.get("invitation");
    let Some(p) = super::invitation::pending(&call.ctx, &course, invitation, &sess).await? else {
        // no `@pending_enrollment`: `redirect_to(course_url(@context.id))`
        return Ok(crate::redirect::found(&format!("{}/courses/{}", call.origin, course.id)));
    };
    let reject = call.params.get("reject").is_some();
    let accept = call.params.get("accept").is_some() && !reject;
    invitation::reinvite(&call.ctx, &course, &p.enrollment).await?;
    if p.enrollment.self_enrolled != Some(true) {
        invitation::store_in_session(&mut sess, course.id, &p.enrollment);
    }
    if let Some(target) = invitation::redirect_for(&call.ctx, locale, &call.origin, course.id, &p.enrollment, &mut sess, accept)
        .map_err(Fallback::after_write)? {
        let mut res = crate::redirect::found(&target);
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
        return Ok(res);
    }
    // a referer that isn't text: `redirect_to` sends its bytes as they came
    let mut raw_target: Option<Vec<u8>> = None;
    // Enrollment#invited? checks the date state even though the explicit
    // action skips check_enrollment's inactive-course redirect.
    let invited = p.enrollment.workflow_state == "rejected"
        || (p.enrollment.state.as_deref() == Some("invited") && p.enrollment.restricted_access != Some(true));
    let (notice, target) = if reject {
        if invited {
            super::invitation::transition(&call.ctx, &course, p.enrollment.id, "rejected").await.map_err(Fallback::after_write)?;
        }
        sess.delete("enrollment_uuid");
        sess.set_str("permissions_key", &crate::routes::courses::settings::random_uuid());
        (if invited { crate::i18n::t(locale, "courses.notices.invitation_cancelled", "Invitation canceled.", &[]) } else { String::new() }, format!("{}/", call.origin))
    } else if accept {
        // `redirect_back_or_to`: a same-host referer, else the course
        // (read before the transition writes)
        let course_url = format!("{}/courses/{}", call.origin, course.id);
        let target = match crate::redirect::back_or(&headers, &call.origin, course_url) {
            Some(t) => t,
            // `redirect_to ""` is the request's own origin
            None => match headers.get(header::REFERER) {
                // `redirect_to ""` is the request's own origin
                Some(v) if v.is_empty() => call.origin.clone(),
                Some(v) => {
                    let b = v.as_bytes();
                    let scheme_len = b.iter().take_while(|c| c.is_ascii_alphanumeric() || b"+-.".contains(c)).count();
                    let has_scheme = b.first().is_some_and(u8::is_ascii_alphabetic) && b.get(scheme_len) == Some(&b':');
                    raw_target = Some(if has_scheme || b.starts_with(b"//") {
                        b.to_vec()
                    } else {
                        [call.origin.as_bytes(), b].concat()
                    });
                    String::new()
                }
                None => call.origin.clone(),
            },
        };
        // write-safety: the reject branch's transition never reaches here
        if invited {
            super::invitation::transition(&call.ctx, &course, p.enrollment.id, "active").await.map_err(Fallback::after_write)?;
        }
        sess.set_str("accepted_enrollment_uuid", &p.enrollment.uuid);
        (if invited { invitation::accepted_notice(locale, &course) } else { String::new() }, target)
    } else {
        (if p.previews { invitation::preview_notice(locale) } else { String::new() }, format!("{}/courses/{}", call.origin, course.id))
    };
    if !notice.is_empty() { sess.flash_keep_set("notice", &notice); }
    let mut res = crate::redirect::found(&target);
    if let Some(raw) = raw_target
        && let Ok(v) = axum::http::HeaderValue::from_bytes(&raw)
    {
        res.headers_mut().insert(header::LOCATION, v);
    }
    res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now_ts));
    Ok(res)
}

// ============================================================================
// Group roster & group user services (`context#roster`, `context#roster_user_services`)
// ============================================================================

async fn group_user_services_page(mut req: Req, raw_group: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_group)?;
    req.ctx.localized = true;
    if req.ctx.login.is_none() {
        let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
            .map(crate::routes::auth::login_redirect::halted_before_cache_buster);
    }
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    // `get_context`: `api_find(Group.active, params[:group_id])`
    let gid = match crate::api::find::group_id(&req.ctx, &raw_group).await? {
        Some(id) if cdb::group_by_id(pool, id).await?.is_some_and(|g| g.workflow_state != "deleted") => id,
        _ => return crate::page::error_pages::not_found_page(&req, &headers, None).await,
    };
    // write-safety-reset: the 404 above renders a page and writes no rows
    let ctx = crate::page::GroupShell::load(&req, &shell, gid, &["read_roster"]).await?;
    if !ctx.can("read_roster") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Group", gid, None)));
    }

    let rows = cdb::group_roster_services(pool, gid).await?;
    let page = ctx.page(super::home_html::roster_services_page(&req, &shell, &format!("/groups/{gid}"), rows).await?);
    page::render(&req, &shell, page).await
}

pub(super) fn services_page(l: &str, prefix: &str, types: &str, help: Option<String>, list: &str) -> Page {
    let left = crate::i18n::direction(l, "left");
    let right = crate::i18n::direction(l, "right");
    let back_lbl = escape_html(&crate::i18n::t(
        l,
        "context.roster_user_services.links.back_to_roster",
        "Back to Roster",
        &[],
    ));
    let svc_types_h = escape_html(&crate::i18n::t(
        l,
        "context.roster_user_services.headings.service_types",
        "Service Types",
        &[],
    ));
    let right_html = format!(
        "<div class=\"rs-margin-bottom\">\n  <a class=\"btn button-sidebar-wide\" href=\"{prefix}/users\"><i class=\"icon-arrow-left\"></i> {back_lbl}</a>\n</div>\n<h2>{svc_types_h}</h2>\n<div>\n  <ul class=\"service_types\">\n{types}  </ul>\n</div>"
    );
    let h1 = escape_html(&crate::i18n::t(
        l,
        "context.roster_user_services.headings.registered_services",
        "Registered Services",
        &[],
    ));
    let p1 = escape_html(&crate::i18n::t(
        l,
        "context.roster_user_services.help.user_services",
        "If other members choose, they can let you see which outside services they've linked to their Canvas account.  This can make it easier to coordinate group projects and also link up outside of class.",
        &[],
    ));
    let p2 = escape_html(&crate::i18n::t(
        l,
        "context.roster_user_services.help.no_services",
        "You haven't linked your user profile to any external services.  You can link your Canvas account to services like X.com.",
        &[],
    ));
    let link_btn = escape_html(&crate::i18n::t(
        l,
        "context.roster_user_services.links.link_service",
        "Link web services to my account",
        &[],
    ));
    let help = help.unwrap_or_else(|| format!(
        "  <p>\n    {p2}\n  </p>\n\
  <p>\n    <a href=\"/profile/settings#registered_web_services\" class=\"btn btn-primary\"><i class=\"icon-link\"></i> {link_btn}</a>\n  </p>\n"
    ));
    let content = format!(
        "<style>\n\
.service_types {{ font-size: 1.2em; font-weight: bold; }}\n\
.service_types li {{ line-height: 2.2em; }}\n\
.service_types li img {{ vertical-align: middle; }}\n\
.user_list {{ padding-{left}: 30px; margin-top: 10px; margin-bottom: 20px; }}\n\
.user_list li {{ font-size: 1.1em; line-height: 1.5em; }}\n\
.service_count {{ font-size: 0.8em; color: #888; }}\n\
.user_list .current_user {{ font-weight: bold; }}\n\
.service_type {{ margin-bottom: 0; }}\n\
.short_description {{ padding-{left}: 30px; font-size: 0.8em; max-width: 500px; }}\n\
.service_type img {{ vertical-align: middle; padding-{right}: 5px; }}\n\
</style>\n\
<h1>{h1}</h1>\n\
<a href=\"/profile/settings\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n\
<p>\n  {p1}\n</p>\n\
{help}{list}"
    );
    Page {
        title: Some(crate::i18n::t(
            l,
            "context.roster_user_services.titles.registered_services",
            "Registered Services",
            &[],
        )),
        js_bundles: vec!["context_roster_user_services"],
        crumbs: vec![
            Crumb::link(crate::i18n::t(l, "crumbs.people", "People", &[]), format!("{prefix}/users")),
            Crumb::link(
                crate::i18n::t(l, "crumbs.registered_services", "Registered Services", &[]),
                format!("{prefix}/user_services"),
            ),
        ],
        active_tab: Some("people".into()),
        instui_topnav: true,
        js_env_from_view: true,
        content,
        right_side: Some(right_html),
        ..Page::default()
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn param_truthy(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "t" | "yes" | "y" | "on"
    )
}

/// `render json: @enrollment`: times in the request's `Time.zone`.
fn ar_enrollment_json(r: &ArEnrollmentRow, zone: &crate::routes::calendar::tz::CalTz) -> Value {
    let fmt_iso = |d: Option<NaiveDateTime>| d.map_or(Value::Null, |d| Value::String(crate::page::env_helpers::iso8601_in(zone, d)));
    let stuck = match r.stuck_sis_fields.as_deref() {
        None | Some("") => json!([]),
        // the column is a comma-separated list
        Some(s) if !s.starts_with("---") => {
            Value::Array(s.split(',').filter(|f| !f.is_empty()).map(|f| Value::String(f.to_string())).collect())
        }
        Some(s) => {
            let items: Vec<Value> = s
                .lines()
                .filter_map(|l| l.trim().strip_prefix("- "))
                .map(|v| Value::String(v.trim_matches(|c| c == '"' || c == '\'' || c == ':').to_string()))
                .collect();
            Value::Array(items)
        }
    };
    json!({
        "enrollment": {
            "id": r.id,
            "user_id": r.user_id,
            "course_id": r.course_id,
            "workflow_state": r.workflow_state,
            "created_at": fmt_iso(r.created_at),
            "updated_at": fmt_iso(r.updated_at),
            "associated_user_id": r.associated_user_id,
            "sis_batch_id": r.sis_batch_id,
            "start_at": fmt_iso(r.start_at),
            "end_at": fmt_iso(r.end_at),
            "course_section_id": r.course_section_id,
            "root_account_id": r.root_account_id,
            "completed_at": fmt_iso(r.completed_at),
            "self_enrolled": r.self_enrolled,
            "grade_publishing_status": r.grade_publishing_status,
            "last_publish_attempt_at": fmt_iso(r.last_publish_attempt_at),
            "stuck_sis_fields": stuck,
            "grade_publishing_message": r.grade_publishing_message,
            "limit_privileges_to_course_section": r.limit_privileges_to_course_section.unwrap_or(false),
            "last_activity_at": fmt_iso(r.last_activity_at),
            "total_activity_time": r.total_activity_time.unwrap_or(0),
            "role_id": r.role_id,
            "sis_pseudonym_id": r.sis_pseudonym_id,
            "last_attended_at": r.last_attended_at.map(|t| crate::time_parse::wide_oj_time(zone, t)),
            "temporary_enrollment_source_user_id": r.temporary_enrollment_source_user_id,
            "temporary_enrollment_pairing_id": r.temporary_enrollment_pairing_id,
            "archived_at": fmt_iso(r.archived_at),
        }
    })
}
