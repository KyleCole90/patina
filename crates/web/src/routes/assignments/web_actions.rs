//! Web & AJAX action handlers for route group `assignments`:
//! - `PUT /courses/:course_id/assignments/:assignment_id/mute` (`assignments#toggle_mute`)
//! - `DELETE /courses/:course_id/assignments/:assignment_id/peer_reviews/:id` (`assignments#delete_peer_review`)
//! - `POST /courses/:course_id/assignments/:assignment_id/assign_peer_reviews` (`assignments#assign_peer_reviews`)
//! - `POST /courses/:course_id/assignments` (`assignments#create` web)
//! - `DELETE /courses/:course_id/assignments/:id` (`assignments#destroy` web)
//! - `POST /courses/:course_id/assignment_groups` (`assignment_groups#create` web)
//! - `POST /selection_test` (`external_content#selection_test`)
//! - `GET /courses/:course_id/external_content/success/:service` (`external_content#success`)

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows};
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, unauthorized,
};
use super::{CwPerm, parse_id, strip_json};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub async fn toggle_mute(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| toggle_mute_action(call, course, asg, lang)).await
}

pub async fn delete_peer_review(
    State(app): State<AppState>,
    Path((course, asg, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = wants_json_request(&req);
    api::serve_json(app, req, move |call| {
        delete_peer_review_action(call, course, asg, id, wants_json, lang)
    })
    .await
}

pub async fn delete_peer_review_method_override(
    State(app): State<AppState>,
    Path((course, asg, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = wants_json_request(&req);
    let hdr_method = req
        .headers()
        .get("x-http-method-override")
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    let is_form = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded")
                || ct.starts_with("multipart/form-data")
        });
    api::serve_json(app, req, move |call| async move {
        let method = if is_form {
            call.params
                .get("_method")
                .map(str::to_ascii_lowercase)
                .or(hdr_method)
        } else {
            hdr_method
        };
        match method.as_deref() {
            Some("delete") => delete_peer_review_action(call, course, asg, id, wants_json, lang).await,
            _ => Err(Fallback("POST peer_review without _method override")),
        }
    })
    .await
}

pub async fn assign_peer_reviews(
    State(app): State<AppState>,
    Path((course, asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = wants_json_request(&req);
    api::serve_json(app, req, move |call| {
        assign_peer_reviews_action(call, course, asg, wants_json, lang)
    })
    .await
}

pub async fn web_create_assignment(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| web_create_assignment_action(call, course, lang)).await
}

pub async fn web_destroy_assignment(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = wants_json_request(&req);
    api::serve_json(app, req, move |call| {
        web_destroy_assignment_action(call, course, id, wants_json, lang)
    })
    .await
}

pub async fn web_create_assignment_group(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        web_create_assignment_group_action(call, course, lang)
    })
    .await
}

pub async fn selection_test(State(app): State<AppState>, req: Request) -> Response {
    let wants_json = wants_json_request(&req);
    api::serve_json(app, req, move |call| selection_test_action(call, wants_json)).await
}

pub async fn external_content_success(
    State(app): State<AppState>,
    Path((_course, _service)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback("external_content#success html view"))
    })
    .await
}

fn wants_json_request(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("application/json"))
}

// ---------------------------------------------------------------------------
// 1. `assignments#toggle_mute`
// ---------------------------------------------------------------------------

async fn toggle_mute_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback("assignments web unauthenticated"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "manage_grades")
                || p.grants(c, me.map(UserId), "view_all_grades")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if asg.workflow_state == "deleted" {
        return Ok(call.error(ApiError::NotFound));
    }

    let toggle_value = call.params.get("status") == Some("true");
    let grades_published = !asg.moderated_grading || asg.grades_published_at.is_some();
    if !toggle_value && !grades_published {
        return Ok(unauthorized(&call));
    }

    // `mute!` / `unmute!` triggers `recompute_student_scores`, notifications, and
    // ActiveModel `as_json(methods: :anonymize_students)` full column serialization.
    // Auth, 404, and moderated grades_published guards are enforced in Rust above.
    Err(Fallback("assignments#toggle_mute active_record as_json and notifications"))
}

// ---------------------------------------------------------------------------
// 2. `assignments#delete_peer_review` & `assignments#assign_peer_reviews`
// ---------------------------------------------------------------------------

async fn delete_peer_review_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_id: String,
    wants_json: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback("assignments web unauthenticated"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course.id, asg_id)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_grade = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "grade"))
        .await?;
    if !can_grade {
        return Ok(unauthorized(&call));
    }

    let req_id = parse_id(strip_json(&raw_id), "assessment_request_id")?;
    let Some(ar) = store::find_assessment_request_for_assignment(pool, asg_id, req_id).await? else {
        if wants_json {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "base": "Delete failed" } }),
            )));
        }
        let loc = format!(
            "{}/courses/{}/assignments/{asg_id}/peer_reviews",
            call.origin, course.id
        );
        return Ok(crate::redirect::found(&loc));
    };

    if ar.peer_review_sub_assignment_id.is_some() && ar.workflow_state == "completed" {
        return Err(Fallback("delete_peer_review completed sub_assignment update"));
    }

    if !wants_json {
        store::delete_assessment_request_by_id(pool, ar.id).await?;
        let loc = format!(
            "{}/courses/{}/assignments/{asg_id}/peer_reviews",
            call.origin, course.id
        );
        return Ok(crate::redirect::found(&loc));
    }

    // ActiveModel `AssessmentRequest#as_json` returns root-wrapped `{"assessment_request": {...}}`.
    Err(Fallback("delete_peer_review json active_model serialization"))
}

async fn assign_peer_reviews_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    wants_json: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback("assignments web unauthenticated"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course.id, asg_id)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_grade = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "grade"))
        .await?;
    if !can_grade {
        return Ok(unauthorized(&call));
    }

    let _ = wants_json;
    Err(Fallback("assignments#assign_peer_reviews creates assessment requests and reminders"))
}

// ---------------------------------------------------------------------------
// 3. `assignments#create` & `#destroy` (web) & `assignment_groups#create` (web)
// ---------------------------------------------------------------------------

async fn web_create_assignment_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback("assignments web unauthenticated"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let can_create = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_assignments_add",
            )
        })
        .await?;
    if !can_create {
        return Ok(unauthorized(&call));
    }

    // `AssignmentsController#create` returns ActiveModel root-wrapped `as_json(permissions: ...)`
    // (used by quick-add modal) with flash[:notice] on HTML redirect.
    Err(Fallback("assignments#create web active_model as_json"))
}

async fn web_destroy_assignment_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    wants_json: bool,
    lang: Option<String>,
) -> Outcome {
    if wants_json {
        return super::api_crud::destroy_action_inner(call, raw_course, raw_asg, lang).await;
    }

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback("assignments web unauthenticated"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_delete = perm
        .ask(|p| p.grants(&p.facts.coursework.assignments[&asg_id], me.map(UserId), "delete"))
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    if store::is_master_course_child_content(pool, "Assignment", asg_id).await? {
        return Err(Fallback("assignment destroy master course child"));
    }
    if store::assignment_has_any_submissions(pool, asg_id).await?
        || store::assignment_has_submittables_or_tags(pool, asg_id).await?
    {
        return Err(Fallback("assignment destroy cascading submissions or linked items"));
    }
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;

    store::soft_delete_assignment(pool, asg_id, existing.assignment_group_id, now).await?;
    if has_students {
        super::enqueue_course_score_recompute(pool, course.id, now).await?;
    }

    let loc = format!("{}/courses/{}/assignments", call.origin, course.id);
    Ok(crate::redirect::found(&loc))
}

async fn web_create_assignment_group_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback("assignments web unauthenticated"));
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_assignments_add",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    Err(Fallback("assignment_groups#create web active_model as_json"))
}

// ---------------------------------------------------------------------------
// 4. `external_content#selection_test` (`POST /selection_test`)
// ---------------------------------------------------------------------------

fn html_escape(s: &str) -> String {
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

fn cgi_escape(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

async fn selection_test_action(call: Call, wants_json: bool) -> Outcome {
    let return_url = call
        .params
        .get("launch_presentation_return_url")
        .map(str::trim)
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let Some(return_url) = return_url else {
        let mut res = Response::new(axum::body::Body::empty());
        *res.status_mut() = StatusCode::BAD_REQUEST;
        let ct = if wants_json {
            "application/json"
        } else {
            "text/html; charset=utf-8"
        };
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static(ct),
        );
        return Ok(res);
    };
    if wants_json {
        return Err(Fallback("selection_test non-html format"));
    }

    let key_esc = html_escape(call.params.get("oauth_consumer_key").unwrap_or(""));
    let ret_esc = html_escape(return_url);
    let use_mode = call.params.get("ext_content_intended_use").unwrap_or("");
    let origin = &call.origin;

    let mut body = String::from("<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body>\n");
    body.push_str(&format!(
        "<p>Consumer Key: <span id=\"consumer_key\">{key_esc}</span></p>\n"
    ));
    if use_mode == "embed" || use_mode == "homework" {
        body.push_str(&format!(
            "<a id=\"image_link\" class=\"link\" href=\"{ret_esc}?return_type=image&amp;url=/images/delete.png&amp;width=16&amp;height=16&amp;alt=delete\">image embed</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"link_link\" class=\"link\" href=\"{ret_esc}?embed_type=link&amp;url=/images/delete.png&amp;title=delete&amp;text=delete+link\">link embed</a><br/>\n"
        ));
    }
    body.push_str(&format!(
        "<a id=\"basic_lti_link\" class=\"link\" href=\"{ret_esc}?return_type=lti_launch_url&amp;url=http://www.example.com&amp;title=lti+link&amp;text=lti+embedded+link\">lti link embed</a><br/>\n"
    ));
    if use_mode == "embed" {
        let ep = cgi_escape("http://www.flickr.com/services/oembed/");
        let fu = cgi_escape("http://www.flickr.com/photos/bees/2341623661/");
        body.push_str(&format!(
            "<a id=\"iframe_link\" class=\"link\" href=\"{ret_esc}?return_type=iframe&amp;url=/images/delete.png&amp;width=100&amp;height=100&amp;title=delete\">iframe embed</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"oembed_link\" class=\"link\" href=\"{ret_esc}?return_type=oembed&amp;endpoint={ep}&amp;url={fu}\">oembed embed</a><br/>\n"
        ));
    } else {
        body.push_str(&format!(
            "<a id=\"bad_url_basic_lti_link\" class=\"link\" href=\"{ret_esc}?return_type=basic_lti&amp;url=asdf&amp;title=lti+link&amp;text=lti+embedded+link\">bad lti link embed (bad url)</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"no_url_basic_lti_link\" class=\"link\" href=\"{ret_esc}?return_type=lti_launch_url&amp;title=lti+link&amp;text=lti+embedded+link\">bad lti link embed (no url)</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"no_text_basic_lti_link\" class=\"link\" href=\"{ret_esc}?return_type=basic_lti&amp;url=http://www.example.com\">bad lti link embed (no text)</a><br/>\n"
        ));
    }
    if use_mode == "homework" {
        let img = cgi_escape(&format!("{origin}/images/delete.png"));
        let rob = cgi_escape(&format!("{origin}/robots.txt"));
        let bad = cgi_escape(&format!("{origin}/images/delete_404.png"));
        body.push_str(&format!(
            "<a id=\"full_url_link\" class=\"link\" href=\"{ret_esc}?return_type=url&amp;url={img}&amp;text=delete&amp;title=delete\">full URL link embed</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"file_link\" class=\"link\" href=\"{ret_esc}?return_type=file&amp;url={img}&amp;text=delete.png\">file embed</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"mime_type_file_link\" class=\"link\" href=\"{ret_esc}?return_type=file&amp;url={rob}&amp;text=robots&amp;content_type=text%2Fplain\">file embed</a><br/>\n"
        ));
        body.push_str(&format!(
            "<a id=\"bad_file_link\" class=\"link\" href=\"{ret_esc}?return_type=file&amp;url={bad}&amp;text=delete.png&amp;content_type=image%2Fpng\">bad file embed</a><br/>\n"
        ));
    }
    if use_mode == "content_package" {
        let img = cgi_escape(&format!("{origin}/images/delete.png"));
        body.push_str(&format!(
            "<a id=\"file_link\" class=\"link\" href=\"{ret_esc}?return_type=file&amp;url={img}&amp;text=delete.png\">file embed</a><br/>\n"
        ));
    }
    body.push_str("</body></html>");

    let mut res = Response::new(axum::body::Body::from(body));
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(res)
}

#[allow(dead_code)]
fn _keep_value(_: Value) {}
