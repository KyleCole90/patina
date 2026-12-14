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
    let json = respond_to_picks_json(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    super::super::grading_content::serve_web(app, req, true, move |call| {
        toggle_mute_action(call, course, asg, (!json).then_some(parts))
    })
    .await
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
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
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
    let headers = req.headers().clone();
    let wants_json = wants_json_request(&req);
    super::super::grading_content::serve_web(app, req, true, move |call| {
        web_create_assignment_action(call, course, headers, wants_json, lang)
    })
    .await
}

pub async fn web_destroy_assignment(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = wants_json_request(&req);
    let xhr = req.headers().get("x-requested-with").and_then(|v| v.to_str().ok()).is_some_and(|v| v.to_ascii_lowercase().contains("xmlhttprequest"));
    api::serve_json(app, req, move |call| {
        web_destroy_assignment_action(call, course, id, wants_json, xhr, lang)
    })
    .await
}

pub async fn web_create_assignment_group(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let wants_json = respond_to_picks_json(&req);
    super::super::grading_content::serve_web(app, req, true, move |call| {
        web_create_assignment_group_action(call, course, lang, headers, wants_json)
    })
    .await
}

pub async fn selection_test(State(app): State<AppState>, req: Request) -> Response {
    let wants_json = wants_json_request(&req);
    api::serve_json_no_csrf(app, req, move |call| selection_test_action(call, wants_json)).await
}

pub async fn external_content_success(
    State(app): State<AppState>,
    Path((course, service)): Path<(String, String)>,
    req: Request,
) -> Response {
    crate::page::serve(app, req, move |req| external_content_success_page(req, course, service)).await
}

/// `ExternalContentController#success` for the `external_tool_dialog` service with a
/// resource-selection `lti_launch_url` return (`convert_resource_selection`): one
/// `LtiLinkItem` in `retrieved_data`, rendered without headers.
async fn external_content_success_page(
    req: crate::page::Req,
    raw_course: String,
    service: String,
) -> Result<Response, Fallback> {
    const FALLBACK: Fallback = Fallback("external_content#success html view");
    let p = &req.params;
    // `params.permit(url text title return_type)`; anything else (an LTI message, `id`,
    // `embed_type`, `parent_frame_context`, `lti_msg`...) takes another branch
    if service != "external_tool_dialog" || raw_course.contains('.') || req.ctx.login.is_none() {
        return Err(FALLBACK);
    }
    let query = p.to_query(&[]);
    let keys_ok = form_urlencoded::parse(query.as_bytes())
        .all(|(k, _)| matches!(k.as_ref(), "return_type" | "url" | "title" | "text"));
    if !keys_ok {
        return Err(FALLBACK);
    }
    let get = |k: &str| p.get(k).filter(|v| !v.is_empty());
    let (Some("lti_launch_url"), Some(url), Some(title), Some(text)) =
        (get("return_type"), get("url"), get("title"), get("text"))
    else {
        return Err(FALLBACK);
    };
    let course_id = parse_id(&raw_course, "course_id")?;
    let shell = crate::page::Shell::load(&req).await?;
    // `get_context` finds a course under any root; the page reads no root
    let ctx = crate::page::CourseShell::load_any_root(&req, &shell, course_id, &[]).await?;
    // `named_context_url(@context, :retrieve_context_external_tools_path, url:)`
    let canvas_url = format!(
        "/courses/{course_id}/external_tools/retrieve?url={}",
        crate::api::params::cgi_escape(url)
    );
    let item = json!({
        "text": text,
        "title": title,
        "url": url,
        "placementAdvice": { "presentationDocumentTarget": "frame" },
        "mediaType": "application/vnd.ims.lti.v1.ltilink",
        "@type": "LtiLinkItem",
        "@id": url,
        "canvasURL": canvas_url,
    });
    let mut env = serde_json::Map::new();
    env.insert("retrieved_data".into(), json!([item]));
    env.insert("lti_response_messages".into(), json!({}));
    env.insert("service".into(), json!(service));
    env.insert("service_id".into(), Value::Null);
    for k in ["message", "log", "error_message", "error_log"] {
        env.insert(k.into(), json!(false));
    }
    let base = &shell.base_url;
    let content = format!(
        " <h2 id=\"dialog_message\" style=\"color: #666; font-size: 24px;\">Retrieving Content...</h2>\n\
<a href=\"{base}/external_content/retrieve/oembed?endpoint=%7B%7B+endpoint+%7D%7D&amp;url=%7B%7B+url+%7D%7D\"\n  \
id=\"oembed_retrieve_url\"\n  style=\"display: none;\">\n    &nbsp;\n</a>\n"
    );
    let mut page = ctx.page(crate::page::Page {
        js_bundles: vec!["external_content_success"],
        env,
        no_headers: true,
        content,
        ..crate::page::Page::default()
    });
    // the layout shows no left side without headers
    page.tabs = None;
    crate::page::render(&req, &shell, page).await
}

/// `respond_to { format.html; format.json }`: Rails ignores a browser-like Accept
/// (one listing `*/*` with other types) unless the request is XHR, and otherwise
/// takes the first of html and json the Accept header lists.
fn respond_to_picks_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let xhr = req
        .headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
    let types: Vec<&str> = accept.split(',').map(|t| t.split(';').next().unwrap_or("").trim()).collect();
    let browser_like = types.len() > 1 && types.contains(&"*/*");
    if browser_like && !xhr {
        return false;
    }
    let pos = |t: &str| types.iter().position(|x| *x == t);
    match (pos("application/json"), pos("text/html")) {
        (Some(j), Some(h)) => j < h,
        (Some(_), None) => true,
        _ => false,
    }
}

pub(super) fn wants_json_request(req: &Request) -> bool {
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
    other_format: Option<axum::http::request::Parts>,
) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };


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
        if other_format.is_some() {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
                "Course",
                course.id,
                Some("assignments"),
            )));
        }
        let locale = crate::api::locale::course_locale_for(&call, &raw_course).await?;
        return crate::api::locale::localized(unauthorized(&call), locale.as_deref()).await;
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
        if other_format.is_some() {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new(
                "Course",
                course.id,
                Some("assignments"),
            )));
        }
        return Ok(unauthorized(&call));
    }

    let result = if toggle_value {
        mute(&call, course.id, asg_id).await?
    } else {
        unmute(&call, course.id, asg_id, grades_published).await?
    };
    if let Some(parts) = other_format {
        use crate::page::error_pages::{ErrorAt, not_acceptable_after_write};
        return not_acceptable_after_write(call.ctx, &parts, ErrorAt::new("Course", course.id, Some("assignments")))
            .await
            .map_err(Fallback::after_write);
    }
    Ok(result)
}

/// `mute!` (`Mutable#mute!` behind `AbstractAssignment#mute!`):
/// `update_attribute(:muted, true)` with its save callbacks, `hide_submissions`,
/// `ensure_post_policy(post_manually: true)`, then
/// `as_json(methods: :anonymize_students)`.
async fn mute(call: &Call, course_id: i64, asg_id: i64) -> Outcome {
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(meta) = store::find_active_assignment_meta(pool, course_id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if meta.muted {
        let row = canvas_db::speedgrader_rows::assignment_by_id(pool, asg_id)
            .await?
            .ok_or(ApiError::NotFound);
        let row = match row {
            Ok(r) => r,
            Err(e) => return Ok(call.error(e)),
        };
        let json = crate::routes::speedgrader::json::assignment_base_as_json(&row);
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "assignment": Value::Object(json) })));
    }
    let pre = av::load_attrs(pool, asg_id).await?;
    store::set_assignment_muted(pool, asg_id, true, now).await?;
    let post = av::load_attrs(pool, asg_id).await.map_err(crate::api::Fallback::after_write)?;
    if !post.same_except_updated_at(&pre) {
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, asg_id, &post.version_yaml(&["context_id", "muted", "context_type", "title", "points_possible", "workflow_state"]), now).await?;
        tx.commit().await?;
    }
    store::touch_assignment_group_of(pool, asg_id, now).await?;
    canvas_db::calendar_rows::touch_context(pool, "Course", course_id, now).await?;

    let hidden_users = store::hide_submissions_for_mute(pool, course_id, asg_id, now)
        .await
        .map_err(Fallback::after_write)?;
    if !hidden_users.is_empty() && store::course_has_student_enrollments(pool, course_id).await.map_err(Fallback::after_write)? {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course_id, super::RecomputeFrom::AfterSave, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    store::ensure_assignment_post_policy(pool, course_id, asg_id, true, now)
        .await
        .map_err(Fallback::after_write)?;

    let row = canvas_db::speedgrader_rows::assignment_by_id(pool, asg_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut json = crate::routes::speedgrader::json::assignment_base_as_json(&row);
    json.insert("anonymize_students".into(), json!(meta.anonymous_grading));
    Ok(call.json(json!({ "assignment": Value::Object(json) })))
}

/// `unmute!` (`Mutable#unmute!` behind `AbstractAssignment#unmute!`):
/// `update_attribute(:muted, false)` with its save callbacks, `post_submissions`,
/// `ensure_post_policy(post_manually: false)`, then
/// `as_json(methods: :anonymize_students)`.
async fn unmute(call: &Call, course_id: i64, asg_id: i64, grades_published: bool) -> Outcome {
    use canvas_db::assignment_versions as av;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(meta) = store::find_active_assignment_meta(pool, course_id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !meta.muted || (!grades_published && meta.anonymous_grading) {
        // `unmute!` returns nil/false: `render json: @assignment, status: :bad_request`
        let row = canvas_db::speedgrader_rows::assignment_by_id(pool, asg_id)
            .await?
            .ok_or(ApiError::NotFound);
        let row = match row {
            Ok(r) => r,
            Err(e) => return Ok(call.error(e)),
        };
        let json = crate::routes::speedgrader::json::assignment_base_as_json(&row);
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({ "assignment": Value::Object(json) })));
    }
    let notifications = canvas_db::submissions_grading::plan_posted_notifications(pool, asg_id, course_id, now).await.map_err(|e| match e {
        canvas_db::submissions_grading::GradeError::Fallback(r) => Fallback(r),
        canvas_db::submissions_grading::GradeError::NilMethod(method) => Fallback::nil_method(method),
        canvas_db::submissions_grading::GradeError::Db(e) => crate::api::raised::db_err(e),
        canvas_db::submissions_grading::GradeError::NotFound => Fallback::NOT_FOUND,
        canvas_db::submissions_grading::GradeError::BadRequest(m)
        | canvas_db::submissions_grading::GradeError::Forbidden(m) => Fallback::raised("StandardError", m),
    })?;

    let pre = av::load_attrs(pool, asg_id).await?;
    store::set_assignment_muted(pool, asg_id, false, now).await?;
    let post = av::load_attrs(pool, asg_id).await.map_err(crate::api::Fallback::after_write)?;
    if !post.same_except_updated_at(&pre) {
        let mut tx = pool.begin().await?;
        av::insert_version(&mut tx, asg_id, &post.version_yaml(&["context_id", "muted", "context_type", "title", "points_possible", "workflow_state"]), now).await?;
        tx.commit().await?;
    }
    // after_save `touch_assignment_group`, `touch_context`
    store::touch_assignment_group_of(pool, asg_id, now).await?;
    canvas_db::calendar_rows::touch_context(pool, "Course", course_id, now).await?;

    crate::routes::modules::module_action::with_module_actions(
        &call.ctx,
        canvas_db::submissions_grading::post_submissions(
            pool,
            asg_id,
            course_id,
            None,
            false,
            false,
            true,
            notifications,
            now,
        ),
    ).await.map_err(Fallback::after_write)?
        .map_err(Fallback::after_write)?;
    // `ensure_post_policy(post_manually: false)`: anonymous assignments stay manual
    if !meta.anonymous_grading {
        store::ensure_assignment_post_policy(pool, course_id, asg_id, false, now).await?;
    }

    let row = canvas_db::speedgrader_rows::assignment_by_id(pool, asg_id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut json = crate::routes::speedgrader::json::assignment_base_as_json(&row);
    // `anonymize_students?` after every submission is posted: only an unpublished
    // moderated anonymous assignment, which `unmute!` refused above
    json.insert("anonymize_students".into(), json!(false));
    Ok(call.json(json!({ "assignment": Value::Object(json) })))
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
        return Err(Fallback::LOGIN_REQUIRED);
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
    // an unknown id: `@request.asset` raises on nil before `respond_to`, a 500 whose
    // body carries the error report's id
    let Some(ar) = store::find_assessment_request_for_assignment(pool, asg_id, req_id).await? else {
        if !store::assessment_request_exists(pool, req_id).await? {
            return Err(Fallback::nil_method("asset"));
        }
        // another assignment's request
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

    let update_sub_after = ar.peer_review_sub_assignment_id.filter(|_| ar.workflow_state == "completed");

    if !wants_json {
        store::delete_assessment_request_by_id(pool, ar.id).await?;
        if let Some(sub_asg_id) = update_sub_after {
            store::update_peer_review_submission_after_ar_destroy(pool, asg_id, sub_asg_id, ar.assessor_id, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        let loc = format!(
            "{}/courses/{}/assignments/{asg_id}/peer_reviews",
            call.origin, course.id
        );
        return Ok(crate::redirect::found(&loc));
    }

    // `render json: @request`: the destroyed record's `as_json`, root-wrapped, without
    // `serialization_excludes` (`uuid`)
    let raw = store::assessment_request_row_json(pool, ar.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    store::delete_assessment_request_by_id(pool, ar.id).await?;
    if let Some(sub_asg_id) = update_sub_after {
        store::update_peer_review_submission_after_ar_destroy(pool, asg_id, sub_asg_id, ar.assessor_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    let mut row = ar_row_as_json(&raw).map_err(Fallback::after_write)?;
    row.remove("uuid");
    Ok(call.enc.render(StatusCode::OK, json!({ "assessment_request": row })))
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
        return Err(Fallback::LOGIN_REQUIRED);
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
        // the HTML form gets Rails' unauthorized page
        if !wants_json {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"))));
        }
        return Ok(unauthorized(&call));
    }
    let made = super::peer_assign::assign(&call, course.id, asg_id, now).await?;
    if wants_json {
        // `render json: request`: each AssessmentRequest under its root, `uuid` excluded
        let mut out = Vec::with_capacity(made.len());
        for id in made {
            let raw = store::assessment_request_row_json(pool, id).await?.ok_or(Fallback::AFTER_WRITE)?;
            let mut row = ar_row_as_json(&raw).map_err(Fallback::after_write)?;
            row.remove("uuid");
            out.push(json!({ "assessment_request": row }));
        }
        return Ok(call.enc.render(StatusCode::OK, Value::Array(out)));
    }
    // `named_context_url(@context, :context_assignment_peer_reviews_url, @assignment.id)`
    let loc = format!("{}/courses/{}/assignments/{}/peer_reviews", call.origin, course.id, asg_id);
    Ok(crate::redirect::found(&loc))
}

// ---------------------------------------------------------------------------
// 3. `assignments#create` & `#destroy` (web) & `assignment_groups#create` (web)
// ---------------------------------------------------------------------------

async fn web_create_assignment_action(
    call: Call,
    raw_course: String,
    headers: axum::http::HeaderMap,
    wants_json: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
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

    // `params[:assignment][:post_to_sis]`, then `params.require(:assignment)`
    let ap = match call.params.value("assignment") {
        None | Some(crate::api::Param::Null | crate::api::Param::Hash(_)) => match call.params.require("assignment") {
            Ok(crate::api::Param::Hash(ap)) => ap,
            _ => {
                let at = crate::page::error_pages::ErrorAt::new("Course", course.id, None);
                return Err(Fallback::parameter_missing_at(at));
            }
        },
        Some(_) => {
            return Err(Fallback::raised(
                "TypeError",
                "no implicit conversion of Symbol into Integer".to_string(),
            ));
        }
    };

    let pool = call.ctx.app.db.default_pool();
    // `set_time_zone`: Time.zone is the user's zone, else the root account's default
    // (the course's own time zone does not enter a create); `time_zone_edited`,
    // the attribute casts, `infer_times` and `infer_all_day` read it
    let (zone, zone_name) = super::assignment_zone(&call).await?;
    // `assignments#create` runs no `SubmittablesGradingPeriodProtection` check
    // no broadcast: the web create saves unpublished, so `should_dispatch_assignment_created?`
    // is false, and new overrides notify only 3 hours after the assignment's creation
    let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
    let sis_syncing = crate::page::env_helpers::account_inherited_bool(&chain, "sis_syncing", false);
    let sis_default_export = crate::page::env_helpers::account_inherited_bool(&chain, "sis_default_grade_export", false);
    let new_sis_enabled = if sis_syncing {
        super::api_crud::course_feature_enabled(&call, course.id, "new_sis_integrations").await?
    } else {
        false
    };
    let sis_require_due_date = new_sis_enabled
        && crate::page::env_helpers::account_inherited_bool(&chain, "sis_require_assignment_due_date", false);
    let sis_name_len_req = new_sis_enabled
        && crate::page::env_helpers::account_inherited_bool(&chain, "sis_assignment_name_length", false);
    let sis_max_name_len: Option<usize> = if sis_name_len_req {
        let mut val = None;
        for a in chain.iter().rev() {
            if let Some(raw) = a.settings.as_deref() {
                if let Ok(y) = canvas_core::yaml::decode(raw) {
                    if let Some(entry) = y.get("sis_assignment_name_length_input") {
                        let inner = entry.get("value").unwrap_or(entry);
                        if let Some(i) = inner.as_i64() {
                            val = Some(i.max(0) as usize);
                            break;
                        } else if let Some(s) = inner.as_str() {
                            val = Some(crate::api::paginate::ruby_to_i128(s).max(0) as usize);
                            break;
                        }
                    }
                }
            }
        }
        Some(val.unwrap_or(0))
    } else {
        None
    };

    let now = call.ctx.clock.now_naive();
    let mut invalid = super::api_crud::ModelErrors::default();
    let title = ap
        .get("title")
        .or_else(|| ap.get("name"))
        .and_then(crate::api::Param::text)
        .unwrap_or("");
    if title.trim().is_empty() {
        invalid.title_blank();
    }

    let grading_type = ap
        .get("grading_type")
        .and_then(crate::api::Param::text)
        .filter(|s| !s.is_empty())
        .unwrap_or("points");
    if !matches!(grading_type, "points" | "percent" | "pass_fail" | "not_graded" | "letter_grade" | "gpa_scale") {
        invalid.grading_type();
    }

    let post_to_sis = match ap.get("post_to_sis") {
        Some(crate::api::Param::Null) | None => sis_default_export,
        Some(v) => super::param_to_bool(v),
    } && grading_type != "not_graded";

    let max_title_len = if post_to_sis {
        sis_max_name_len.unwrap_or(255)
    } else {
        255
    };
    if title.chars().count() > max_title_len && grading_type != "not_graded" {
        if max_title_len == 255 {
            invalid.title_too_long();
        } else {
            invalid.title_too_long_max(max_title_len);
        }
    }

    // `@assignment.quiz_lti! if params.key?(:quiz_lti) || params[:assignment][:quiz_lti]`:
    // with the course's quiz tool, an external tool assignment tagged with that tool
    let quiz_lti = call.params.has("quiz_lti") || ap.get("quiz_lti").is_some_and(|v| !matches!(v, crate::api::Param::Null));
    let quiz_tool = if quiz_lti {
        let tool = store::course_quiz_lti_tool(pool, course.id, &chain_ids).await?;
        if tool.as_ref().is_some_and(|t| t.lti_version.as_deref() == Some("1.3")) {
            return Err(Fallback("assignments#create web quiz_lti 1.3"));
        }
        tool
    } else {
        None
    };
    let submission_types_str = match ap.get("submission_types").and_then(crate::api::Param::text) {
        _ if quiz_tool.is_some() => "external_tool".to_string(),
        None | Some("") => {
            if grading_type == "not_graded" {
                "not_graded".to_string()
            } else {
                "none".to_string()
            }
        }
        Some(raw) => {
            let parts: Vec<&str> = raw.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
            if parts.is_empty() {
                "none".to_string()
            } else {
                parts.join(",")
            }
        }
    };

    let parse_opt_date = |key: &str| -> Option<chrono::NaiveDateTime> {
        match ap.get(key) {
            None | Some(crate::api::Param::Null) => None,
            Some(p) => match p.text() {
                None | Some("") => None,
                Some(s) => crate::time_parse::ar_cast(&zone, s, call.ctx.clock.now_naive())
                    .map(super::micros),
            },
        }
    };
    // `infer_times`: `CanvasTime.fancy_midnight` in `Time.zone`
    let fancy = |d: chrono::NaiveDateTime| zone.local_to_utc(super::fancy_midnight(zone.utc_to_local(d)));
    let due_at = parse_opt_date("due_at").map(fancy);
    let unlock_at = parse_opt_date("unlock_at");
    let lock_at = parse_opt_date("lock_at").map(fancy);
    if super::api_crud::due_outside_availability(due_at, unlock_at, lock_at) {
        invalid.add(super::api_crud::Check::DueDate, "must be between availability dates", None);
    } else if sis_require_due_date && post_to_sis && grading_type != "not_graded" && due_at.is_none() {
        invalid.add(super::api_crud::Check::DueDate, "cannot be blank when Post to Sis is checked", None);
    }

    let points_possible: Option<f64> = match ap.get("points_possible") {
        None | Some(crate::api::Param::Null) => None,
        Some(p) => match p.text() {
            None | Some("") => None,
            Some(_) => {
                let v = super::peer_review_crud::ruby_to_f64(p);
                if !v.is_finite() {
                    return Err(Fallback::raised("FloatDomainError", format!("{v}")));
                }
                Some(v)
            }
        },
    };
    let gradeable = !matches!(submission_types_str.as_str(), "not_graded" | "wiki_page");
    invalid.points(points_possible, None, gradeable);

    let mut hide_in_gradebook = ap.get("hide_in_gradebook").is_some_and(super::param_to_bool);
    let mut omit_from_final_grade = ap.get("omit_from_final_grade").is_some_and(super::param_to_bool);
    // `update_new_quizzes_params`: only for a `quiz_lti?` assignment, merged into
    // `settings["new_quizzes"]` in this order
    let mut new_quizzes = serde_json::Map::new();
    if quiz_tool.is_some() {
        let (nq, bad_nq_type) = new_quizzes_settings(ap);
        if bad_nq_type {
            invalid.new_quizzes_type();
        }
        new_quizzes = nq;
        if let Some(t) = new_quizzes.get("type").and_then(Value::as_str) {
            hide_in_gradebook = t == "ungraded_survey";
            omit_from_final_grade = t == "ungraded_survey";
        }
    }
    let settings = (!new_quizzes.is_empty()).then(|| json!({ "new_quizzes": new_quizzes }));
    invalid.hide_in_gradebook(hide_in_gradebook, omit_from_final_grade, points_possible.filter(|_| gradeable));

    // Validate `assignment_group_id` lookup BEFORE returning validation errors (Rails `find` runs before save)
    let explicit_group_id = if let Some(ag_p) = ap.get("assignment_group_id") {
        let s = ag_p.text().unwrap_or("").trim();
        if s.is_empty() {
            None
        } else {
            let gid = s.parse::<i64>().unwrap_or(0);
            if gid <= 0 {
                let at = crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"));
                return Err(Fallback::not_found_at(at));
            }
            let Some(g) = store::find_active_assignment_group(pool, course.id, gid).await? else {
                let at = crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"));
                return Err(Fallback::not_found_at(at));
            };
            Some(g.id)
        }
    } else {
        None
    };

    if !invalid.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, invalid.render(false)));
    }

    let group_id = match explicit_group_id {
        Some(gid) => gid,
        None => {
            store::ensure_default_assignment_group(pool, course.id, Some(course.root_account_id), now)
                .await?
                .id
        }
    };

    let position = match ap.get("position").and_then(super::param_to_i32) {
        Some(p) => p,
        None => canvas_db::assignments_submittable::acts_as_list_bottom(pool, group_id).await? + 1,
    };
    let (all_day, all_day_date) = super::all_day_interpretation(due_at.map(|d| zone.utc_to_local(d)), None, false, None);
    let only_visible_to_overrides = ap
        .get("only_visible_to_overrides")
        .is_some_and(super::param_to_bool);
    let important_dates = ap.get("important_dates").is_some_and(super::param_to_bool);
    let description_owned: Option<String> = match ap.get("description").and_then(crate::api::Param::text) {
        Some(d) if !d.is_empty() && (d.contains('<') || d.contains("http://") || d.contains("https://")) => {
            Some(super::api_crud::incoming_description(&call, d).await?)
        }
        Some(d) => Some(d.to_string()),
        None => None,
    };
    let description = description_owned.as_deref();
    let peer_reviews = ap.get("peer_reviews").is_some_and(super::param_to_bool);
    let automatic_peer_reviews = peer_reviews && ap.get("automatic_peer_reviews").is_some_and(super::param_to_bool);
    let anonymous_peer_reviews = peer_reviews && ap.get("anonymous_peer_reviews").is_some_and(super::param_to_bool);
    let intra_group_peer_reviews = peer_reviews && ap.get("intra_group_peer_reviews").is_some_and(super::param_to_bool);
    let peer_review_count = if peer_reviews {
        ap.get("peer_review_count").and_then(super::param_to_i32).unwrap_or(0).max(0)
    } else {
        0
    };
    let peer_reviews_due_at = if peer_reviews {
        parse_opt_date("peer_reviews_due_at")
    } else {
        None
    };
    let grade_group_students_individually = ap.get("grade_group_students_individually").is_some_and(super::param_to_bool);
    let group_category_id = ap
        .get("group_category_id")
        .and_then(crate::api::Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&id| id > 0);
    let grading_standard_id = ap
        .get("grading_standard_id")
        .and_then(crate::api::Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&id| id > 0);
    let sis_source_id = ap.get("sis_assignment_id").and_then(crate::api::Param::text);
    let integration_id = ap.get("integration_id").and_then(crate::api::Param::text);
    let integration_data_yaml: Option<String> = match ap.get("integration_data") {
        Some(crate::api::Param::Hash(h)) if !h.is_empty() => Some(super::yaml_encode_param_hash(h)?),
        _ => None,
    };
    let freeze_on_copy = ap.get("freeze_on_copy").is_some_and(super::param_to_bool);
    let suppress_assignment = ap.get("suppress_assignment").is_some_and(super::param_to_bool);
    let lti_context_id = if let Some(sp) = ap.get("secure_params").and_then(crate::api::Param::text).filter(|s| !s.is_empty()) {
        super::api_crud::decode_secure_params_lti_id(sp)?.unwrap_or(super::random_uuid_v4()?)
    } else {
        super::random_uuid_v4()?
    };
    let time_zone_edited = Some(zone_name.as_str());
    let muted = true;

    let slm = super::NewAssignmentSave::plan(&call, course.id, "assignments#create web test_mode sync SLM edge case").await?;
    let new_id = store::create_assignment(
        pool,
        &store::NewAssignmentRow {
            course_id: course.id,
            root_account_id: Some(course.root_account_id),
            assignment_group_id: group_id,
            title,
            description,
            position,
            points_possible,
            grading_type,
            grading_standard_id,
            submission_types: &submission_types_str,
            workflow_state: "unpublished",
            due_at,
            unlock_at,
            lock_at,
            all_day,
            all_day_date,
            only_visible_to_overrides,
            omit_from_final_grade,
            hide_in_gradebook,
            post_to_sis,
            peer_reviews,
            automatic_peer_reviews,
            peer_review_count,
            peer_reviews_due_at,
            intra_group_peer_reviews,
            anonymous_peer_reviews,
            group_category_id,
            grade_group_students_individually,
            allowed_attempts: None,
            allowed_extensions: None,
            important_dates,
            sis_source_id,
            integration_id,
            integration_data: integration_data_yaml.as_deref(),
            lti_context_id: &lti_context_id,
            time_zone_edited,
            muted,
            now,
        },
    )
    .await?;
    if freeze_on_copy || suppress_assignment {
        store::set_assignment_extra_flags(
            pool,
            new_id,
            None,
            None,
            freeze_on_copy.then_some(true),
            suppress_assignment.then_some(true),
            None,
            None,
            None,
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    // `update_cached_due_dates?` holds for a new record: `mark_module_progressions_outdated`
    store::mark_course_progressions_outdated(pool, course.id).await?;
    // `setup_valid_quiz_lti_settings!` runs before `quiz_lti!` looks for the tool
    if quiz_lti {
        store::update_assignment_peer_review_flags(pool, new_id, Some(false), Some(false)).await?;
    }
    if let Some(ref v) = settings {
        store::set_assignment_settings(pool, new_id, &v.to_string()).await?;
    }
    if let Some(ref tool) = quiz_tool {
        store::insert_assignment_external_tool_tag(
            pool,
            new_id,
            tool.id,
            tool.name.as_deref().unwrap_or("No title"),
            tool.url.as_deref(),
            Some(course.root_account_id),
            now,
        )
        .await?;
    }

    // `@assignment.save`, as API create: the new record's version, the default
    // post policy, and the participation counts refresh of an unpublished save
    super::api_crud::write_create_versions_in(
        pool,
        super::api_crud::CreateCaller::Rest,
        new_id,
        (!zone.is_utc()).then_some(&zone),
        &[],
        now,
    )
    .await?;
    slm.after_create(&call, course.id, course.root_account_id, new_id, me, "rust:assignments#create", now).await?;

    if !wants_json {
        let loc = format!("{}/courses/{}/assignments/{new_id}", call.origin, course.id);
        return Ok(with_flash_notice(
            &call,
            &headers,
            crate::redirect::found(&loc),
            "Assignment was successfully created.",
        ));
    }

    // Compute `rights_status` for ActiveModel `as_json(permissions: { user:, session: })`.
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![new_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut aperm = CwPerm::load(&call, &gscope, &cw_scope).await.map_err(Fallback::after_write)?;
    let perms_obj = aperm
        .ask(|p| {
            let a_fact = &p.facts.coursework.assignments[&new_id];
            let u = me.map(UserId);
            json!({
                "read": p.grants(a_fact, u, "read"),
                "read_own_submission": p.grants(a_fact, u, "read_own_submission"),
                "submit": p.grants(a_fact, u, "submit"),
                "attach_submission_comment_files": p.grants(a_fact, u, "attach_submission_comment_files"),
                "grade": p.grants(a_fact, u, "grade"),
                "manage_files_add": p.grants(a_fact, u, "manage_files_add"),
                "manage_files_edit": p.grants(a_fact, u, "manage_files_edit"),
                "manage_files_delete": p.grants(a_fact, u, "manage_files_delete"),
                "set_grading_scheme": p.grants(a_fact, u, "set_grading_scheme"),
                "create": p.grants(a_fact, u, "create"),
                "update": p.grants(a_fact, u, "update"),
                "delete": p.grants(a_fact, u, "delete"),
                "manage_assign_to": p.grants(a_fact, u, "manage_assign_to"),
            })
        })
        .await?;

    let fmt_ts = |t: Option<chrono::NaiveDateTime>| -> Value {
        t.map_or(Value::Null, |dt| {
            Value::String(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        })
    };
    let fmt_dt = |d: Option<chrono::NaiveDate>| -> Value {
        d.map_or(Value::Null, |dt| Value::String(dt.format("%Y-%m-%d").to_string()))
    };
    let mut a = serde_json::Map::with_capacity(88);
    a.insert("id".into(), json!(new_id));
    a.insert("title".into(), json!(title));
    a.insert("description".into(), json!(description));
    a.insert("due_at".into(), fmt_ts(due_at));
    a.insert("unlock_at".into(), fmt_ts(unlock_at));
    a.insert("lock_at".into(), fmt_ts(lock_at));
    a.insert("points_possible".into(), json!(points_possible));
    a.insert("min_score".into(), Value::Null);
    a.insert("max_score".into(), Value::Null);
    a.insert("mastery_score".into(), Value::Null);
    a.insert("grading_type".into(), json!(grading_type));
    a.insert("submission_types".into(), json!(submission_types_str));
    a.insert("workflow_state".into(), json!("unpublished"));
    a.insert("context_id".into(), json!(course.id));
    a.insert("context_type".into(), json!("Course"));
    a.insert("assignment_group_id".into(), json!(group_id));
    a.insert("grading_standard_id".into(), json!(grading_standard_id));
    a.insert("created_at".into(), fmt_ts(Some(now)));
    a.insert("updated_at".into(), fmt_ts(Some(now)));
    a.insert("submissions_downloads".into(), json!(0));
    a.insert("peer_review_count".into(), json!(peer_review_count));
    a.insert("peer_reviews_due_at".into(), fmt_ts(peer_reviews_due_at));
    a.insert("peer_reviews_assigned".into(), json!(false));
    a.insert("peer_reviews".into(), json!(peer_reviews));
    a.insert("automatic_peer_reviews".into(), json!(automatic_peer_reviews));
    a.insert("all_day".into(), json!(all_day));
    a.insert("all_day_date".into(), fmt_dt(all_day_date));
    a.insert("could_be_locked".into(), json!(false));
    a.insert("cloned_item_id".into(), Value::Null);
    a.insert("position".into(), json!(position));
    a.insert("migration_id".into(), Value::Null);
    a.insert("grade_group_students_individually".into(), json!(grade_group_students_individually));
    a.insert("anonymous_peer_reviews".into(), json!(anonymous_peer_reviews));
    a.insert("time_zone_edited".into(), json!(time_zone_edited));
    a.insert("turnitin_enabled".into(), json!(false));
    a.insert("allowed_extensions".into(), json!([]));
    a.insert(
        "turnitin_settings".into(),
        json!({
            "originality_report_visibility": "immediate",
            "s_paper_check": "1",
            "internet_check": "1",
            "journal_check": "1",
            "exclude_biblio": "1",
            "exclude_quoted": "1",
            "exclude_type": "0",
            "exclude_value": "",
            "submit_papers_to": "1",
        }),
    );
    a.insert("muted".into(), json!(muted));
    a.insert("group_category_id".into(), json!(group_category_id));
    a.insert("freeze_on_copy".into(), json!(freeze_on_copy));
    a.insert("copied".into(), json!(false));
    a.insert("only_visible_to_overrides".into(), json!(only_visible_to_overrides));
    a.insert("post_to_sis".into(), json!(post_to_sis));
    a.insert("integration_id".into(), json!(integration_id));
    let idata_json = super::yaml_hash_to_json(integration_data_yaml.as_deref()).unwrap_or_else(|_| json!({}));
    a.insert("integration_data".into(), idata_json);
    a.insert("turnitin_id".into(), Value::Null);
    a.insert("moderated_grading".into(), json!(false));
    a.insert("grades_published_at".into(), Value::Null);
    a.insert("omit_from_final_grade".into(), json!(omit_from_final_grade));
    a.insert("vericite_enabled".into(), json!(false));
    a.insert("intra_group_peer_reviews".into(), json!(intra_group_peer_reviews));
    a.insert("lti_context_id".into(), json!(lti_context_id));
    a.insert("anonymous_instructor_annotations".into(), json!(false));
    a.insert("duplicate_of_id".into(), Value::Null);
    a.insert("anonymous_grading".into(), json!(false));
    a.insert("graders_anonymous_to_graders".into(), json!(false));
    a.insert("grader_count".into(), json!(0));
    a.insert("grader_comments_visible_to_graders".into(), json!(true));
    a.insert("grader_section_id".into(), Value::Null);
    a.insert("final_grader_id".into(), Value::Null);
    a.insert("grader_names_visible_to_final_grader".into(), json!(true));
    a.insert("duplication_started_at".into(), Value::Null);
    a.insert("importing_started_at".into(), Value::Null);
    a.insert("allowed_attempts".into(), Value::Null);
    a.insert("root_account_id".into(), json!(course.root_account_id));
    a.insert("sis_source_id".into(), json!(sis_source_id));
    a.insert("migrate_from_id".into(), Value::Null);
    a.insert("settings".into(), settings.clone().unwrap_or(Value::Null));
    a.insert("annotatable_attachment_id".into(), Value::Null);
    a.insert("important_dates".into(), json!(important_dates));
    a.insert("hide_in_gradebook".into(), json!(hide_in_gradebook));
    a.insert("ab_guid".into(), json!([]));
    a.insert("parent_assignment_id".into(), Value::Null);
    a.insert("sub_assignment_tag".into(), Value::Null);
    a.insert("has_sub_assignments".into(), json!(false));
    a.insert("rubric_self_assessment_enabled".into(), json!(false));
    a.insert("suppress_assignment".into(), json!(suppress_assignment));
    a.insert("peer_review_submission_required".into(), json!(!quiz_lti));
    a.insert("peer_review_across_sections".into(), json!(!quiz_lti));
    a.insert("lti_resource_link_custom_params".into(), Value::Null);
    a.insert("lti_resource_link_lookup_uuid".into(), Value::Null);
    a.insert("lti_resource_link_url".into(), Value::Null);
    a.insert("lti_resource_link_title".into(), Value::Null);
    a.insert("line_item_resource_id".into(), Value::Null);
    a.insert("line_item_tag".into(), Value::Null);
    a.insert("permissions".into(), perms_obj);
    let body = json!({ "assignment": Value::Object(a) });
    Ok(call.enc.render(StatusCode::CREATED, body))
}

async fn web_destroy_assignment_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    wants_json: bool,
    xhr: bool,
    lang: Option<String>,
) -> Outcome {
    if wants_json {
        // write-safety: returns: no later code runs
        // outside `/api` a `RecordNotFound` renders the HTML 404 page
        return super::api_crud::destroy_action_inner(call, raw_course, raw_asg, lang)
            .await
            .and_then(crate::routes::auth::login_redirect::web_not_found)
            .map(|res| crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res));
    }

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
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
    let asg_mid = canvas_db::master_courses::content_migration_id(pool, "Assignment", asg_id).await?;
    if crate::master_courses::is_editing_restricted(
        pool,
        asg_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::Assignment,
        canvas_db::master_courses::EditType::Any,
    )
    .await?
    {
        return Ok(unauthorized(&call));
    }

    // `@assignment.destroy`, the API's cascade
    super::destroy::destroy_cascade(&call, &course, &existing, asg_id, now).await?;

    let loc = format!("{}/courses/{}/assignments", call.origin, course.id);
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, crate::redirect::found(&loc)))
}

async fn web_create_assignment_group_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
    headers: axum::http::HeaderMap,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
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
    let (allowed, can_read, can_update, can_delete) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let u = me.map(UserId);
            (
                p.grants(c, u, "manage_assignments_add"),
                ["read", "view_all_grades", "manage_grades"].iter().any(|r| p.grants(c, u, r)),
                p.grants(c, u, "manage_assignments_edit"),
                p.grants(c, u, "manage_assignments_delete"),
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let Some(crate::api::Param::Hash(gp)) = call.params.value("assignment_group") else {
        let at = crate::page::error_pages::ErrorAt::new("Course", course.id, None);
        return Err(Fallback::parameter_missing_at(at));
    };
    if let Some(id_val) = gp.get("integration_data") {
        let ok = matches!(id_val, crate::api::Param::Hash(_) | crate::api::Param::Null)
            || id_val.text().is_some_and(str::is_empty);
        if !ok {
            return Ok(super::groups_api::invalid_integration_data_response());
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let (rules, rule_errors) = super::groups_api::parse_and_validate_rules(gp.get("rules"), 0)?;
    // `generate_default_values`
    let raw_name = gp.get("name").and_then(crate::api::Param::text).unwrap_or("").trim().to_string();
    if let Some(errors) = super::groups_api::group_errors(gp.get("name").and_then(crate::api::Param::text), &rule_errors) {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, errors));
    }
    let name = if raw_name.is_empty() { "Assignments".to_string() } else { raw_name };
    let group_weight = gp
        .get("group_weight")
        .and_then(super::param_to_f64)
        .filter(|w| !w.is_nan())
        .unwrap_or(0.0);
    let sis_source_id = gp.get("sis_source_id").and_then(crate::api::Param::text);
    let integration_data_yaml: Option<String> = match gp.get("integration_data") {
        Some(crate::api::Param::Hash(h)) if !h.is_empty() => Some(super::yaml_encode_param_hash(h)?),
        _ => None,
    };
    let explicit_pos = gp.get("position").and_then(super::param_to_i32);
    let position = match explicit_pos {
        Some(p) => p,
        None => store::next_assignment_group_position(pool, course.id).await?,
    };
    let created = store::create_assignment_group(
        pool,
        &store::NewAssignmentGroup {
            course_id: course.id,
            root_account_id: Some(course.root_account_id),
            name: &name,
            default_assignment_name: &super::singularize_en(&name),
            position,
            group_weight,
            rules: rules.as_deref(),
            sis_source_id,
            integration_data: integration_data_yaml.as_deref(),
            now,
        },
    )
    .await?;
    if let Some(scheme) = gp.get("assignment_weighting_scheme").and_then(crate::api::Param::text) {
        store::set_assignment_group_weighting_scheme(pool, created.id, Some(scheme))
            .await
            .map_err(Fallback::after_write)?;
    }
    store::move_new_assignment_group_to_top(pool, course.id, created.id, position, now).await?;
    // `update_student_grades`: group_weight changed from nil
    if store::course_has_student_enrollments(pool, course.id).await? {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now).await?;
    }

    let flash = "Assignment Group was successfully created.";
    if !wants_json {
        let loc = format!("{}/courses/{}/assignments", call.origin, course.id);
        return Ok(with_flash_notice(&call, &headers, crate::redirect::found(&loc), flash));
    }
    let raw = store::assignment_group_row_json(pool, created.id)
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let mut row = ar_row_as_json(&raw).map_err(Fallback::after_write)?;
    // `serialize :integration_data, type: Hash` reads nil as {}
    let idata_json = super::yaml_hash_to_json(integration_data_yaml.as_deref()).unwrap_or_else(|_| json!({}));
    row.insert("integration_data".into(), idata_json);
    if let Some(Value::Number(w)) = row.get("group_weight") {
        row.insert("group_weight".into(), json!(w.as_f64().unwrap_or(0.0)));
    }
    row.insert(
        "permissions".into(),
        json!({ "read": can_read || allowed || can_update, "create": allowed, "update": can_update, "delete": can_delete }),
    );
    let res = call.enc.render(StatusCode::CREATED, json!({ "assignment_group": row }));
    Ok(with_flash_notice(&call, &headers, res, flash))
}

/// A `row_to_json` row as `ActiveRecord#as_json` writes its plain columns: timestamps
/// in API time format.
pub(super) fn ar_row_as_json(raw: &str) -> Result<serde_json::Map<String, Value>, Fallback> {
    let Ok(Value::Object(mut row)) = serde_json::from_str::<Value>(raw) else {
        return Err(Fallback::AFTER_WRITE);
    };
    for (k, v) in row.iter_mut() {
        if let (true, Value::String(t)) = (k.ends_with("_at"), &*v) {
            let t = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f")
                .map_err(|_| Fallback::AFTER_WRITE)?;
            *v = json!(api::json::time(t.and_utc()));
        }
    }
    Ok(row)
}

/// `flash[:notice] = msg`: the session cookie carries it to the next page.
fn with_flash_notice(call: &Call, headers: &axum::http::HeaderMap, mut res: Response, msg: &str) -> Response {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    {
        let key = &call.ctx.app.cookie_key;
        let now = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, headers, now);
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                (
                    "flashes",
                    marshal_hash(vec![("notice", SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8))]),
                ),
            ]),
        );
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    }
    res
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
        return Err(Fallback::UNKNOWN_FORMAT);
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

/// `update_new_quizzes_params` for a `quiz_lti?` new record: `settings["new_quizzes"]`
/// gets `type` then `anonymous_participants`, each only when its param is present.
/// Returns `(map, invalid_type)` where `invalid_type` is true when `new_quizzes_quiz_type`
/// is not one of the allowed values.
pub(super) fn new_quizzes_settings(
    ap: &indexmap::IndexMap<String, crate::api::Param>,
) -> (serde_json::Map<String, Value>, bool) {
    let mut nq = serde_json::Map::new();
    let mut invalid_type = false;
    // `.present?`: a JSON `false` is blank too
    let present = |k: &str| {
        ap.get(k)
            .filter(|p| !matches!(p, crate::api::Param::Bool(false)))
            .and_then(crate::api::Param::text)
            .filter(|s| !s.trim().is_empty())
    };
    if let Some(t) = present("new_quizzes_quiz_type") {
        if !matches!(t, "graded_quiz" | "graded_survey" | "ungraded_survey") {
            invalid_type = true;
        }
        nq.insert("type".into(), json!(t));
    }
    if let Some(v) = present("new_quizzes_anonymous_submission") {
        // `ActiveModel::Type::Boolean.new.cast`
        let on = !matches!(v.to_ascii_lowercase().as_str(), "0" | "f" | "false" | "off");
        nq.insert("anonymous_participants".into(), json!(on));
    }
    (nq, invalid_type)
}
