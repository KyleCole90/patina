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
use axum::response::Response;
use canvas_db::courses_rows as cdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::page::nav::Crumb;
use crate::page::{self, CourseShell, Owner, Page, Req, Shell};
use crate::routes::courses::{
    Outcome, Perm, accept_language, english, find_course_full, require_user, strip_json,
    unauthorized,
};

const STATS_RIGHTS: &[&str] = &["read_reports"];
const COPY_RIGHTS: &[&str] = &["read", "read_as_admin"];
const ROSTER_USER_RIGHTS: &[&str] = &["read_roster", "read_as_admin"];

// ============================================================================
// Route handlers
// ============================================================================

pub async fn course_statistics(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if course_id.ends_with(".json") {
        let lang = accept_language(&req);
        return api::serve(app, req, move |call| {
            course_statistics_json_action(call, course_id, lang)
        })
        .await;
    }
    page::serve(app, req, move |r| course_statistics_page(r, course_id)).await
}

pub async fn course_copy_get(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| course_copy_page(r, course_id)).await
}

pub async fn course_copy_post(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        course_copy_post_action(call, course_id, lang)
    })
    .await
}

pub async fn roster_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| roster_user_page(r, course_id, id)).await
}

pub async fn unenroll_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        unenroll_user_action(call, course_id, id, lang)
    })
    .await
}

pub async fn conclude_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        conclude_user_action(call, course_id, id, true, lang)
    })
    .await
}

pub async fn unconclude_user(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        conclude_user_action(call, course_id, id, false, lang)
    })
    .await
}

pub async fn enroll_users(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        enroll_users_action(call, course_id, lang)
    })
    .await
}

pub async fn student_view(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        student_view_action(call, course_id, lang)
    })
    .await
}

pub async fn student_view_with_redirect(
    State(app): State<AppState>,
    Path((course_id, _redir)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        student_view_action(call, course_id, lang)
    })
    .await
}

pub async fn leave_student_view(
    State(app): State<AppState>,
    Path(_course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |_call| async move {
        Err(Fallback("courses#leave_student_view session mutation"))
    })
    .await
}

pub async fn reset_test_student(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        reset_test_student_action(call, course_id, lang)
    })
    .await
}

pub async fn enrollment_invitation(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        enrollment_invitation_action(call, course_id, lang)
    })
    .await
}

pub async fn group_roster(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| group_roster_page(r, group_id)).await
}

pub async fn group_user_services(
    State(app): State<AppState>,
    Path(group_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| group_user_services_page(r, group_id)).await
}

// ============================================================================
// GET /courses/:course_id/statistics
// ============================================================================

async fn course_statistics_json_action(
    call: Call,
    raw_course: String,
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

async fn course_statistics_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("statistics format suffix"));
    }
    let cid: i64 = raw_course
        .parse()
        .map_err(|_| Fallback("non-numeric course_id"))?;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view masquerade bar"));
    }
    let ctx = CourseShell::load(&req, &shell, cid, STATS_RIGHTS).await?;
    if !ctx.can("read_reports") {
        return Err(Fallback("statistics not authorized"));
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = cdb::course_by_id(pool, cid).await? else {
        return Err(Fallback("course not found"));
    };
    let stats = cdb::course_statistics_counts(pool, cid).await?;
    if stats.media_file_count > 0 || stats.has_quizzes {
        // Quiz question count deserializes YAML quiz_data; let Rails compute when quizzes exist.
        return Err(Fallback("statistics with quizzes or media files"));
    }

    let course_name = course.name.as_deref().unwrap_or("");
    let esc_name = escape_html(course_name);
    let quota_bytes = course.storage_quota.unwrap_or(524_288_000);
    let allotted = format_size_mb(quota_bytes);
    let uploaded = format_size_mb(stats.files_size);
    let files_label = if stats.file_count == 1 {
        "1 file".to_string()
    } else {
        format!("{} files", stats.file_count)
    };

    let mut env = Map::new();
    env.insert(
        "RECENT_STUDENTS_URL".into(),
        json!(format!("{}/api/v1/courses/{cid}/recent_students", req.base_url())),
    );

    let content = format!(
        concat!(
            "<div style=\"padding: 0 20px;\" id=\"stats\">\n",
            "  <h1>Statistics for {esc_name}</h1>\n",
            "  <div id=\"reports-tabs\" style=\"display:none;\">\n",
            "    <ul>\n",
            "      <li><a href=\"#tab-totals\">Totals</a></li>\n",
            "      <li><a href=\"#tab-assignments\">Assignments</a></li>\n",
            "      <li><a href=\"#tab-students\" id=\"students_stats_tab\">Students</a></li>\n",
            "      <li><a href=\"#tab-files\">File Storage</a></li>\n",
            "    </ul>\n",
            "    <div class=\"stats\" id=\"tab-totals\">\n",
            "      <h2>Running Totals</h2>\n",
            "      <table>\n",
            "        <tr><td>Discussions</td><td>{topics}</td></tr>\n",
            "        <tr><td class=\"indent\">Discussion Posts</td><td class=\"indent\">{entries}</td></tr>\n",
            "        <tr><td>Assignments</td><td>{assignments_total}</td></tr>\n",
            "        <tr><td class=\"indent\">Assignment Groups</td><td class=\"indent\">{assignment_groups}</td></tr>\n",
            "        <tr><td class=\"indent\">Course Rubrics</td><td class=\"indent\">{course_rubrics}</td></tr>\n",
            "        <tr><td class=\"indent\">All Rubrics</td><td class=\"indent\">{all_rubrics}</td></tr>\n",
            "        <tr><td>Active Students</td><td>{active_students}</td></tr>\n",
            "        <tr><td class=\"indent\">Unaccepted Students</td><td class=\"indent\">{inactive_students}</td></tr>\n",
            "        <tr><td>Quizzes</td><td class=\"quiz_count\">0</td></tr>\n",
            "        <tr><td class=\"indent\">Quiz Questions</td><td class=\"indent quiz_question_count\">0</td></tr>\n",
            "        <tr><td class=\"indent\">Quiz Submissions</td><td class=\"indent quiz_submission_count\">0</td></tr>\n",
            "      </table>\n",
            "    </div>\n",
            "    <div class=\"stats\" id=\"tab-assignments\">\n",
            "      <h2>Assignments Usage Report</h2>\n",
            "      <table>\n",
            "        <thead><tr><th>Submission Type</th><th># Assignments</th><th># Submissions</th></tr></thead>\n",
            "        <tfoot><tr><th>All Assignments</th><th>{submittable_assignments}</th><th>{total_submissions}</th></tr></tfoot>\n",
            "        <tbody>\n",
            "          <tr><td>File Upload</td><td>{a_upload}</td><td>{s_upload}</td></tr>\n",
            "          <tr><td>Text Entry</td><td>{a_text}</td><td>{s_text}</td></tr>\n",
            "          <tr><td>Website URL</td><td>{a_url}</td><td>{s_url}</td></tr>\n",
            "          <tr><td>Quiz</td><td>{a_quiz}</td><td>{s_quiz}</td></tr>\n",
            "          <tr><td>Discussion Topic</td><td>{a_disc}</td><td>{s_disc}</td></tr>\n",
            "          <tr><td>Student Annotation</td><td id=\"student-annotation-assignment-count\">{a_annot}</td><td id=\"student-annotation-submission-count\">{s_annot}</td></tr>\n",
            "        </tbody>\n",
            "      </table>\n",
            "    </div>\n",
            "    <div id=\"tab-students\">\n",
            "      <h2>Recently Logged-In Users</h2>\n",
            "      <ul class=\"item_list\"></ul>\n",
            "    </div>\n",
            "    <div class=\"stats\" id=\"tab-files\">\n",
            "      <h2>File Storage</h2>\n",
            "      <table>\n",
            "        <tr><td>Allotted Storage:</td><td style=\"padding-left: 10px; text-align: right;\">{allotted}</td><td></td></tr>\n",
            "        <tr><td>Uploaded Files:</td><td style=\"padding-left: 10px; text-align: right;\">{uploaded}</td><td style=\"padding-left: 10px; text-align: right;\">{files_label}</td></tr>\n",
            "      </table>\n",
            "    </div>\n",
            "  </div>\n",
            "</div>"
        ),
        esc_name = esc_name,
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
    );

    let page = ctx.page(Page {
        title: Some(format!("Course Statistics: {course_name}")),
        js_bundles: vec!["course_statistics"],
        css_bundles: vec!["statistics"],
        env,
        crumbs: vec![Crumb::text("Statistics")],
        active_tab: Some("settings"),
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

fn format_size_mb(bytes: i64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes == 0 || b < KB {
        format!("{b:.1} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.1} GB", b / GB)
    }
}

// ============================================================================
// GET / POST /courses/:course_id/copy (`courses#copy` & `courses#copy_course`)
// ============================================================================

async fn course_copy_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("courses#copy format suffix"));
    }
    let cid: i64 = raw_course
        .parse()
        .map_err(|_| Fallback("non-numeric course_id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, cid, COPY_RIGHTS).await?;
    if !ctx.can("read_as_admin") {
        return Err(Fallback("courses#copy not authorized"));
    }
    let _ = Owner::SiteAdmin;
    Err(Fallback("courses#copy HTML form"))
}

async fn course_copy_post_action(
    call: Call,
    raw_course: String,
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
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (can_read, can_read_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (
                p.grants(c, Some(UserId(me)), "read"),
                p.grants(c, Some(UserId(me)), "read_as_admin"),
            )
        })
        .await?;
    if !can_read || !can_read_admin {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("courses#copy_course migration creation"))
}

// ============================================================================
// GET /courses/:course_id/users/:id (`context#roster_user`)
// ============================================================================

async fn roster_user_page(req: Req, raw_course: String, raw_id: String) -> Result<Response, Fallback> {
    if raw_course.contains('.') || raw_id.contains('.') {
        return Err(Fallback("roster_user format suffix"));
    }
    let cid: i64 = raw_course
        .parse()
        .map_err(|_| Fallback("non-numeric course_id"))?;
    let _uid: i64 = raw_id
        .parse()
        .map_err(|_| Fallback("non-numeric user_id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, cid, ROSTER_USER_RIGHTS).await?;
    if !ctx.can("read_roster") {
        return Err(Fallback("roster_user not authorized"));
    }
    Err(Fallback("context#roster_user HTML view"))
}

// ============================================================================
// DELETE /courses/:course_id/unenroll/:id (`courses#unenroll_user`)
// DELETE /courses/:course_id/conclude_user/:id (`courses#conclude_user`)
// POST /courses/:course_id/unconclude_user/:id (`courses#unconclude_user`)
// ============================================================================

async fn unenroll_user_action(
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
    let eid: i64 = clean_id
        .parse()
        .map_err(|_| Fallback("unenroll_user non-numeric id"))?;
    let pool = call.ctx.app.db.default_pool();
    let Some(enr) = cdb::course_enrollment_by_id(pool, course.id, eid).await? else {
        return Ok(call.error(ApiError::NotFound));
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
    Err(Fallback("courses#unenroll_user destroy callbacks"))
}

async fn conclude_user_action(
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
    let eid: i64 = clean_id
        .parse()
        .map_err(|_| Fallback("conclude_user non-numeric id"))?;
    let pool = call.ctx.app.db.default_pool();
    let Some(enr) = cdb::course_enrollment_by_id(pool, course.id, eid).await? else {
        return Ok(call.error(ApiError::NotFound));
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
    if is_conclude {
        Err(Fallback("courses#conclude_user callbacks"))
    } else {
        Err(Fallback("courses#unconclude_user callbacks"))
    }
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
    let enrollment_type = call
        .params
        .get("enrollment_type")
        .filter(|s| !s.is_empty())
        .unwrap_or("StudentEnrollment");
    if call.params.get("role_id").is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("enroll_users custom role_id"));
    }
    let right = match enrollment_type {
        "StudentEnrollment" => "add_student_to_course",
        "TeacherEnrollment" => "add_teacher_to_course",
        "TaEnrollment" => "add_ta_to_course",
        "DesignerEnrollment" => "add_designer_to_course",
        "ObserverEnrollment" => "add_observer_to_course",
        _ => return Err(Fallback("enroll_users custom enrollment_type")),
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
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), right))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("courses#enroll_users enrollment creation"))
}

// ============================================================================
// Student view / test student / enrollment_invitation
// ============================================================================

async fn student_view_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    // Rack::MethodOverride: the masquerade bar's "Leave Student View" link
    // posts `_method=delete`, which Rails routes to leave_student_view.
    if call.params.get("_method").is_some() {
        return Err(Fallback("courses#student_view _method override"));
    }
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
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "use_student_view"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    Err(Fallback("courses#student_view session mutation"))
}

async fn reset_test_student_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let _course = match find_course_full(&call, &raw_course, false).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    Err(Fallback("courses#reset_test_student cascade destroy"))
}

async fn enrollment_invitation_action(
    call: Call,
    raw_course: String,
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
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    if !cdb::user_has_pending_course_enrollment(pool, course.id, me).await? {
        return Ok(crate::redirect::found(&format!(
            "{}/courses/{}",
            call.origin, course.id
        )));
    }
    Err(Fallback("courses#enrollment_invitation accept/reject"))
}

// ============================================================================
// Group roster & group user services (`context#roster`, `context#roster_user_services`)
// ============================================================================

async fn group_roster_page(req: Req, raw_group: String) -> Result<Response, Fallback> {
    if raw_group.contains('.') {
        return Err(Fallback("group roster format suffix"));
    }
    let gid: i64 = raw_group
        .parse()
        .map_err(|_| Fallback("non-numeric group_id"))?;
    let _shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    if cdb::group_by_id(pool, gid).await?.is_none() {
        return Err(Fallback("group not found"));
    }
    Err(Fallback("context#roster group HTML view"))
}

async fn group_user_services_page(req: Req, raw_group: String) -> Result<Response, Fallback> {
    if raw_group.contains('.') {
        return Err(Fallback("group user_services format suffix"));
    }
    let gid: i64 = raw_group
        .parse()
        .map_err(|_| Fallback("non-numeric group_id"))?;
    let _shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    if cdb::group_by_id(pool, gid).await?.is_none() {
        return Err(Fallback("group not found"));
    }
    Err(Fallback("context#roster_user_services group HTML view"))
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
