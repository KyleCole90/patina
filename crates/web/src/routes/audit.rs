//! Route group `audit`:
//! - `AuthenticationAuditApiController` (3 routes)
//! - `CourseAuditApiController` (2 routes)
//! - `GradeChangeAuditApiController` (12 routes)

mod auth;
mod bookmark;
mod course;
mod grade_change;
mod linked;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::get;

use super::courses::accept_language;
use super::ported;
use crate::AppState;
use crate::api;
use grade_change::CourseOtherParams;

pub fn routes() -> Router<AppState> {
    Router::new()
        // Authentication audit
        .route("/api/v1/audit/authentication/users/{user_id}", ported(get(auth_for_user)))
        .route("/api/v1/audit/authentication/accounts/{account_id}", ported(get(auth_for_account)))
        .route("/api/v1/audit/authentication/logins/{login_id}", ported(get(auth_for_login)))
        // Course audit
        .route("/api/v1/audit/course/courses/{course_id}", ported(get(course_for_course)))
        .route("/api/v1/audit/course/accounts/{account_id}", ported(get(course_for_account)))
        // Grade change audit
        .route("/api/v1/audit/grade_change/courses/{course_id}", ported(get(gc_for_course)))
        .route(
            "/api/v1/audit/grade_change/assignments/{assignment_id}",
            ported(get(gc_for_assignment)),
        )
        .route("/api/v1/audit/grade_change/students/{student_id}", ported(get(gc_for_student)))
        .route("/api/v1/audit/grade_change/graders/{grader_id}", ported(get(gc_for_grader)))
        .route("/api/v1/audit/grade_change", ported(get(gc_query)))
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/assignments/{assignment_id}",
            ported(get(gc_course_assignment)),
        )
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/assignments/{assignment_id}/graders/{grader_id}",
            ported(get(gc_course_assignment_grader)),
        )
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/assignments/{assignment_id}/graders/{grader_id}/students/{student_id}",
            ported(get(gc_course_assignment_grader_student)),
        )
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/assignments/{assignment_id}/students/{student_id}",
            ported(get(gc_course_assignment_student)),
        )
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/graders/{grader_id}",
            ported(get(gc_course_grader)),
        )
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/graders/{grader_id}/students/{student_id}",
            ported(get(gc_course_grader_student)),
        )
        .route(
            "/api/v1/audit/grade_change/courses/{course_id}/students/{student_id}",
            ported(get(gc_course_student)),
        )
}

async fn auth_for_user(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| auth::for_user(call, id, lang)).await
}

async fn auth_for_account(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| auth::for_account(call, id, lang)).await
}

async fn auth_for_login(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| auth::for_login(call, id, lang)).await
}

async fn course_for_course(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    api::serve(app, Request::from_parts(parts, body), move |call| course::for_course(call, id, lang, facts)).await
}

async fn course_for_account(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    api::serve(app, Request::from_parts(parts, body), move |call| course::for_account(call, id, lang, facts)).await
}

async fn gc_for_course(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| grade_change::for_course(call, id, lang)).await
}

async fn gc_for_assignment(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| grade_change::for_assignment(call, id, lang)).await
}

async fn gc_for_student(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| grade_change::for_student(call, id, lang)).await
}

async fn gc_for_grader(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| grade_change::for_grader(call, id, lang)).await
}

async fn gc_query(State(app): State<AppState>, req: Request) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| grade_change::query(call, lang)).await
}

async fn gc_course_assignment(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams { course_id, assignment_id: Some(assignment_id), ..Default::default() };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}

async fn gc_course_assignment_grader(
    State(app): State<AppState>,
    Path((course_id, assignment_id, grader_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams {
        course_id,
        assignment_id: Some(assignment_id),
        grader_id: Some(grader_id),
        ..Default::default()
    };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}

async fn gc_course_assignment_grader_student(
    State(app): State<AppState>,
    Path((course_id, assignment_id, grader_id, student_id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams {
        course_id,
        assignment_id: Some(assignment_id),
        grader_id: Some(grader_id),
        student_id: Some(student_id),
    };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}

async fn gc_course_assignment_student(
    State(app): State<AppState>,
    Path((course_id, assignment_id, student_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams {
        course_id,
        assignment_id: Some(assignment_id),
        student_id: Some(student_id),
        ..Default::default()
    };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}

async fn gc_course_grader(
    State(app): State<AppState>,
    Path((course_id, grader_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams { course_id, grader_id: Some(grader_id), ..Default::default() };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}

async fn gc_course_grader_student(
    State(app): State<AppState>,
    Path((course_id, grader_id, student_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams {
        course_id,
        grader_id: Some(grader_id),
        student_id: Some(student_id),
        ..Default::default()
    };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}

async fn gc_course_student(
    State(app): State<AppState>,
    Path((course_id, student_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let p = CourseOtherParams { course_id, student_id: Some(student_id), ..Default::default() };
    api::serve(app, req, move |call| grade_change::for_course_and_other(call, p, lang)).await
}
