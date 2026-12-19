//! Read-state endpoints in `submissions_api`:
//! - `mark_submission_read` (`PUT .../read`)
//! - `mark_submission_unread` (`DELETE .../read`)
//! - `mark_submission_item_read` (`PUT .../read/:item`)
//! - `mark_bulk_submissions_as_read` (`PUT .../submissions/bulk_mark_read`)
//! - `submissions_clear_unread` (`PUT .../submissions/:user_id/clear_unread`)
//! - `document_annotations_read_state` & `mark_document_annotations_read`
//! - `rubric_assessments_read_state` & `mark_rubric_assessments_read`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, assignment_post_manually, compute_read_state,
};
use serde_json::json;

use super::{
    SubPerm, get_user_considering_section, parse_local_id, resolve_course_or_section,
    sub_encryption_key, sub_jwt_key,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{
    Outcome, accept_language, english, english_context, require_user, ruby_array, unauthorized,
    view,
};

const VALID_CONTENT_ITEMS: &[&str] = &["grade", "comment", "rubric"];

fn no_content() -> Response {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(axum::body::Body::empty())
        .unwrap()
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn course_mark_read(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        change_read_state_action(call, Some(course_id), None, assignment_id, user_id, "read", lang)
    })
    .await
}

pub(super) async fn section_mark_read(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        change_read_state_action(call, None, Some(section_id), assignment_id, user_id, "read", lang)
    })
    .await
}

pub(super) async fn course_mark_unread(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        change_read_state_action(call, Some(course_id), None, assignment_id, user_id, "unread", lang)
    })
    .await
}

pub(super) async fn section_mark_unread(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        change_read_state_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            user_id,
            "unread",
            lang,
        )
    })
    .await
}

/// `POST` with `_method=PUT` (Rack::MethodOverride), as jQuery sends it.
pub(super) async fn course_mark_item_read_override(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id, item)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        super::require_put_override(&call)?;
        mark_item_read_action(call, Some(course_id), None, assignment_id, user_id, item, lang).await
    })
    .await
}

pub(super) async fn course_mark_item_read(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id, item)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        mark_item_read_action(call, Some(course_id), None, assignment_id, user_id, item, lang)
    })
    .await
}

/// `POST` with `_method=PUT` (Rack::MethodOverride), as jQuery sends it.
pub(super) async fn section_mark_item_read_override(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id, item)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| async move {
        super::require_put_override(&call)?;
        mark_item_read_action(call, None, Some(section_id), assignment_id, user_id, item, lang).await
    })
    .await
}

pub(super) async fn section_mark_item_read(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id, item)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        mark_item_read_action(call, None, Some(section_id), assignment_id, user_id, item, lang)
    })
    .await
}

pub(super) async fn course_bulk_mark_read(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_mark_read_action(call, Some(course_id), None, lang)
    })
    .await
}

pub(super) async fn section_bulk_mark_read(
    State(app): State<AppState>,
    Path(section_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        bulk_mark_read_action(call, None, Some(section_id), lang)
    })
    .await
}

pub(super) async fn course_clear_unread(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        clear_unread_action(call, Some(course_id), None, user_id, lang)
    })
    .await
}

pub(super) async fn section_clear_unread(
    State(app): State<AppState>,
    Path((section_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        clear_unread_action(call, None, Some(section_id), user_id, lang)
    })
    .await
}

pub(super) async fn course_doc_annotations_read_state(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        pref_read_state_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            user_id,
            "unread_submission_annotations",
            lang,
        )
    })
    .await
}

pub(super) async fn section_doc_annotations_read_state(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        pref_read_state_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            user_id,
            "unread_submission_annotations",
            lang,
        )
    })
    .await
}

pub(super) async fn course_mark_doc_annotations_read(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        mark_pref_read_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            user_id,
            "unread_submission_annotations",
            lang,
        )
    })
    .await
}

pub(super) async fn section_mark_doc_annotations_read(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        mark_pref_read_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            user_id,
            "unread_submission_annotations",
            lang,
        )
    })
    .await
}

pub(super) async fn course_rubric_read_state(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        pref_read_state_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            user_id,
            "unread_rubric_comments",
            lang,
        )
    })
    .await
}

pub(super) async fn section_rubric_read_state(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        pref_read_state_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            user_id,
            "unread_rubric_comments",
            lang,
        )
    })
    .await
}

pub(super) async fn course_mark_rubric_read(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        mark_pref_read_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            user_id,
            "unread_rubric_comments",
            lang,
        )
    })
    .await
}

pub(super) async fn section_mark_rubric_read(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        mark_pref_read_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            user_id,
            "unread_rubric_comments",
            lang,
        )
    })
    .await
}

// ---------------------------------------------------------------------------
// Implementations
// ---------------------------------------------------------------------------

async fn change_read_state_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_user: String,
    new_state: &'static str,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let uid = match get_user_considering_section(&call, &ctx, &raw_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let sub_id = sdb::find_or_create_submission_minimal(
        pool,
        ctx.course.id,
        asg.id,
        uid,
        asg.root_account_id,
        now,
    )
    .await?;

    apply_change_read_state(&call, ctx.course.id, asg.id, sub_id, viewer, domain_root, new_state)
        .await?;
    Ok(no_content())
}

pub(crate) async fn apply_change_read_state(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    sub_id: i64,
    viewer: i64,
    domain_root: i64,
    new_state: &str,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        submissions: vec![sub_id],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg_id],
        include_comments: true,
        include_read_state: true,
        viewer: Some(viewer),
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &rows.submissions, domain_root).await?;

    let s = &rows.submissions[&sub_id];
    let a = &rows.assignments[&asg_id];
    let current = compute_read_state(&extras, s, a, Some(viewer));
    if current == new_state {
        return Ok(());
    }

    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;
    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(call, &gs, &cw, None).await?;
    let post_manually = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            assignment_post_manually(&av, a)
        })
        .await?;
    let content_posted = if post_manually { s.posted_at.is_some() } else { true };

    // `Submission#change_read_state`: the stream item, then
    // `ContentParticipation.create_or_update`, which leaves it alone
    sdb::update_stream_item_instances_read_state(pool, sub_id, viewer, new_state).await?;
    sdb::participate_submission_counted(
        pool,
        sub_id,
        course_id,
        viewer,
        a.root_account_id,
        "grade",
        new_state,
        content_posted,
        None,
        now,
    )
    .await?;
    Ok(())
}

async fn mark_item_read_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_user: String,
    item: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let uid = match get_user_considering_section(&call, &ctx, &raw_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let Some(sub_id) = sdb::submission_id_for_assignment_and_user(pool, asg.id, uid).await? else {
        // Unsaved `Submission.new`: `ContentParticipation#save!` fails `content_id` presence validation -> 422
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": [{ "field": "content_id", "message": "can't be blank", "error_code": "blank" }] }),
        )));
    };

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        submissions: vec![sub_id],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;

    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let (allowed, post_manually) = perm
        .ask(|p| {
            let ps = p.facts.coursework.submissions.get(&sub_id);
            let ok = ps.is_some_and(|s| p.grants(s, Some(UserId(viewer)), "mark_item_read"));
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            (ok, assignment_post_manually(&av, &rows.assignments[&asg.id]))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let item = super::strip_json_suffix(&item);
    if !VALID_CONTENT_ITEMS.contains(&item) {
        // `ContentParticipation#save!` fails its inclusion validation before any write
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": [{
                "field": "content_item",
                "message": "is not included in the list",
                "error_code": "inclusion"
            }] }),
        )));
    }

    if item == "comment" {
        sdb::mark_visible_comments_viewed(pool, sub_id, viewer, now).await?;
    }

    let s = &rows.submissions[&sub_id];
    let content_posted = if post_manually { s.posted_at.is_some() } else { true };
    sdb::participate_submission(
        pool,
        sub_id,
        ctx.course.id,
        s.user_id,
        asg.root_account_id,
        item,
        "read",
        content_posted,
        now,
    )
    .await?;

    // Recompute effective read_state for stream_item_instances update
    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg.id],
        include_comments: true,
        include_read_state: true,
        viewer: Some(s.user_id),
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &rows.submissions, domain_root).await?;
    let new_state = compute_read_state(&extras, s, &rows.assignments[&asg.id], Some(s.user_id));
    sdb::update_stream_item_instances_read_state(pool, sub_id, s.user_id, new_state).await?;

    Ok(no_content())
}

async fn bulk_mark_read_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;

    let raw_ids = ruby_array(&call.params, "submissionIds").unwrap_or_default();
    let ids: Vec<i64> = raw_ids.iter().filter_map(|s| s.parse::<i64>().ok()).collect();
    let subs = sdb::course_submissions_by_ids(pool, ctx.course.id, &ids).await?;
    for (sub_id, owner_id, asg_id, _root_id) in subs {
        if owner_id == viewer {
            apply_change_read_state(
                &call,
                ctx.course.id,
                asg_id,
                sub_id,
                viewer,
                domain_root,
                "read",
            )
            .await?;
        }
    }
    Ok(no_content())
}

async fn clear_unread_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let is_site_admin_mgr = perm
        .ask(|p| p.grants(p.account(p.site_admin()), Some(UserId(viewer)), "manage_students"))
        .await?;
    if !is_site_admin_mgr {
        return Ok(unauthorized(&call));
    }
    // `User.find(params[:user_id])`, `Course.find(params[:course_id])`
    let pool = call.ctx.app.db.default_pool();
    let find_id = |raw: &str| super::strip_json_suffix(raw).parse::<i64>().ok();
    // (`get_course_from_section` sets `params[:course_id]` on the section route)
    let course_id = match raw_course.as_deref() {
        Some(raw) => find_id(raw),
        None => Some(ctx.course.id),
    };
    let Some(course_id) = course_id.filter(|&id| id == ctx.course.id) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(user_id) = find_id(&raw_user) else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !canvas_db::submissions_grading::user_exists(pool, user_id).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let now = call.ctx.clock.now_naive();
    // `Canvas::Errors.capture(..., :warn)` only logs: the error_report reporter runs at `:error`
    if !canvas_db::submissions_grading::clear_unread_submissions(pool, course_id, user_id, now).await? {
        return Err(Fallback::nil_method("refresh_unread_count"));
    }
    Ok(no_content())
}

async fn pref_read_state_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_user: String,
    pref_key: &'static str,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let uid = match get_user_considering_section(&call, &ctx, &raw_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let Some(sub_id) = sdb::submission_id_for_assignment_and_user(pool, asg.id, uid).await? else {
        return Ok(call.json(json!({ "read": true })));
    };

    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(uid)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        submissions: vec![sub_id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .coursework
                .submissions
                .get(&sub_id)
                .is_some_and(|s| p.grants(s, Some(UserId(viewer)), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let unread = sdb::user_preference_truthy(pool, uid, pref_key, sub_id).await?;
    Ok(call.json(json!({ "read": !unread })))
}

async fn mark_pref_read_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_user: String,
    pref_key: &'static str,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let uid = match get_user_considering_section(&call, &ctx, &raw_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let Some(sub_id) = sdb::submission_id_for_assignment_and_user(pool, asg.id, uid).await? else {
        if uid != viewer {
            return Ok(unauthorized(&call));
        }
        return Ok(call.json(json!({ "read": true })));
    };

    if uid != viewer {
        return Ok(unauthorized(&call));
    }

    sdb::delete_user_preference(pool, uid, pref_key, sub_id).await?;
    Ok(call.json(json!({ "read": true })))
}
