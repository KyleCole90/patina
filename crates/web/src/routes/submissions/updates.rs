//! Grading/comment/submission writes and preview routes for route group `submissions`:
//! - `PUT /api/v1/{courses,sections}/:id/assignments/:asg_id/submissions/:user_id` (`submissions_api#update`)
//! - `PUT /api/v1/{courses,sections}/:id/assignments/:asg_id/anonymous_submissions/:anon_id` (`submissions_api#update_anonymous`)
//! - `POST /api/v1/{courses,sections}/:id/assignments/:asg_id/submissions` (`submissions#create` API)
//! - `POST /courses/:id/assignments/:asg_id/submissions` (`submissions#create` web)
//! - `PUT /courses/:id/assignments/:asg_id/submissions/:id` (`submissions#update` web)
//! - `GET /courses/:id/assignments/:asg_id/submissions/:id` (`submissions/previews#show`)
//! - `GET /courses/:id/assignments/:asg_id/anonymous_submissions/:anon_id` (`submissions/anonymous_previews#show`)

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::Submission as PolicySubmission;
use canvas_policy::facts::Settings;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submission::SubmissionArgs;
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, assignment_post_manually, full_submission_json,
};
use serde_json::{Value, json};

use super::{
    SubPerm, get_user_considering_section, has_str, includes_param, parse_local_id,
    resolve_course_or_section, sub_encryption_key, sub_jwt_key, value_to_boolean,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::{
    Outcome, accept_language, english, english_context, require_user, unauthorized, view,
};

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn course_api_update(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        api_update_action(call, Some(course_id), None, assignment_id, Some(user_id), None, lang)
    })
    .await
}

pub(super) async fn section_api_update(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        api_update_action(call, None, Some(section_id), assignment_id, Some(user_id), None, lang)
    })
    .await
}

pub(super) async fn course_api_update_anonymous(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        api_update_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            None,
            Some(anonymous_id),
            lang,
        )
    })
    .await
}

pub(super) async fn section_api_update_anonymous(
    State(app): State<AppState>,
    Path((section_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        api_update_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            None,
            Some(anonymous_id),
            lang,
        )
    })
    .await
}

pub(super) async fn course_api_create(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_submission_action(call, Some(course_id), None, assignment_id, true, lang)
    })
    .await
}

pub(super) async fn section_api_create(
    State(app): State<AppState>,
    Path((section_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_submission_action(call, None, Some(section_id), assignment_id, true, lang)
    })
    .await
}

pub(super) async fn web_create(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_submission_action(call, Some(course_id), None, assignment_id, false, lang)
    })
    .await
}

pub(super) async fn web_update(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req);
    api::serve_json(app, req, move |call| {
        web_update_action(call, course_id, assignment_id, user_id, lang, json)
    })
    .await
}

/// `POST` with `_method=PUT` (Rack::MethodOverride), as SpeedGrader sends it.
pub(super) async fn web_update_override(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req);
    api::serve_json(app, req, move |call| async move {
        super::require_put_override(&call)?;
        web_update_action(call, course_id, assignment_id, user_id, lang, json).await
    })
    .await
}

fn accepts_json(req: &Request) -> bool {
    crate::routes::modules::wants_json(
        req.headers().get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()),
    )
}

// ---------------------------------------------------------------------------
// 1. `submissions_api#update` & `#update_anonymous`
// ---------------------------------------------------------------------------

fn param_bool(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) => false,
        Some(Param::Bool(b)) => *b,
        Some(other) => value_to_boolean(other.text()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn api_update_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_user: Option<String>,
    raw_anon: Option<String>,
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

    let Some(asg_id) = parse_local_id(&raw_asg)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let is_anon = raw_anon.is_some();
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, true).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    if asg.kind == "PeerReviewSubAssignment" {
        return Err(Fallback("submissions_api#update peer_review sub_assignment"));
    }

    let sub_param = match call.params.value("submission") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let comment_param = match call.params.value("comment") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let has_rubric = matches!(call.params.value("rubric_assessment"), Some(Param::Hash(_)));

    // Moderated grading unpublished guard
    if let Some(sp) = sub_param {
        let has_posted_grade = sp.get("posted_grade").is_some_and(|v| !matches!(v, Param::Null));
        let is_provisional = param_bool(sp.get("provisional"));
        if has_posted_grade && !is_provisional && asg.moderated_grading && asg.grades_published_at.is_none() {
            return Ok(unauthorized(&call));
        }
    }

    // Resolve target student (either by anonymous_id or user_id)
    let target_uid = if let Some(ref anon) = raw_anon {
        let clean_anon = super::strip_json_suffix(anon);
        let Some(sub_row) = sdb::find_submission_by_anonymous_id(pool, asg.id, clean_anon).await?
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        let uid_str = sub_row.user_id.to_string();
        match get_user_considering_section(&call, &ctx, &uid_str).await? {
            Ok(u) => u,
            Err(r) => return Ok(r),
        }
    } else if let Some(ref raw_u) = raw_user {
        match get_user_considering_section(&call, &ctx, raw_u).await? {
            Ok(u) => u,
            Err(r) => return Ok(r),
        }
    } else {
        return Ok(call.error(ApiError::NotFound));
    };

    // Load assignment & existing submission (if any) for visibility + Submission policy
    let existing_sub = sdb::find_submission_basic(pool, asg.id, target_uid).await?;
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        submissions: existing_sub.as_ref().map(|s| vec![s.id]).unwrap_or_default(),
        users: vec![viewer, target_uid],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let asg_row = &rows.assignments[&asg.id];
    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;

    let synth_sub = PolicySubmission {
        id: 0,
        assignment_id: asg.id,
        course_id: CourseId(ctx.course.id),
        user_id: UserId(target_uid),
        workflow_state: "unsubmitted".into(),
        submission_type: None,
        score: None,
        submitted_at: None,
        graded_at: None,
        posted_at: None,
        excused: false,
        grade_matches_current_submission: None,
        grader_id: None,
        grading_period_id: None,
        turnitin_data: Settings::default(),
    };
    let existing_sub_id = existing_sub.as_ref().map(|s| s.id);
    let (visible_to_target, is_published, can_grade, can_comment, is_admin_in_ctx) = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let vis = av.assignment_visible_to_user(asg_row, Some(target_uid));
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let pa = &p.facts.coursework.assignments[&asg.id];
            let sub_fact = existing_sub_id
                .and_then(|id| p.facts.coursework.submissions.get(&id))
                .unwrap_or(&synth_sub);
            let grd = p.grants(sub_fact, me, "grade");
            let cmt = p.grants(sub_fact, me, "comment");
            let adm = p.grants(c, me, "manage_grades") || p.grants(c, me, "read_as_admin");
            (vis, pa.published(), grd, cmt, adm)
        })
        .await?;

    if !visible_to_target {
        if asg_row.workflow_state == "published" {
            return Ok(unauthorized(&call));
        }
        return Err(Fallback("submissions_api#update unpublished assignment visibility"));
    }

    let needs_grade_perm = sub_param.is_some() || has_rubric;
    if needs_grade_perm && !can_grade {
        return Ok(unauthorized(&call));
    }
    if !needs_grade_perm && !can_comment {
        if is_published && (asg.peer_reviews || asg.group_category_id.is_some()) {
            return Err(Fallback("submissions_api#update peer/group comment policy"));
        }
        return Ok(unauthorized(&call));
    }

    // Check `GradeError`: cannot simultaneously grade and excuse
    if let Some(sp) = sub_param {
        let has_grade = sp.get("posted_grade").is_some_and(|v| !matches!(v, Param::Null));
        let excused = param_bool(sp.get("excuse"));
        if excused && has_grade {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "Cannot simultaneously grade and excuse an assignment" }),
            )));
        }
    }

    // Fast path 1: pure plain-text comment addition (no grading, status, sticker, rubric,
    // group_comment, attachments, media, moderation, or notifications).
    let is_pure_comment = sub_param.is_none() && !has_rubric && comment_param.is_some();
    if is_pure_comment {
        let cp = comment_param.unwrap();
        let text_comment = cp.get("text_comment").and_then(Param::text).unwrap_or("");
        let has_files = cp.get("file_ids").is_some_and(|v| !matches!(v, Param::Null));
        let has_media = cp.get("media_comment_id").and_then(Param::text).is_some_and(|s| !s.is_empty());
        let is_group_comment = param_bool(cp.get("group_comment"));
        let has_attempt = cp.get("attempt").is_some_and(|v| !matches!(v, Param::Null));

        if !has_files
            && !has_media
            && !is_group_comment
            && !has_attempt
            && !text_comment.is_empty()
            && !text_comment.contains('<')
            && text_comment.len() <= 16_384
            && asg.group_category_id.is_none()
            && !asg.moderated_grading
            && !asg.anonymous_grading.unwrap_or(false)
            && !sdb::any_notifications_exist(pool).await?
        {
            let sub_id = sdb::find_or_create_submission_minimal(
                pool,
                ctx.course.id,
                asg.id,
                target_uid,
                asg.root_account_id,
                now,
            )
            .await?;
            let sub_basic = sdb::find_submission_basic(pool, asg.id, target_uid)
                .await?
                .ok_or(Fallback("submissions_api#update reload sub"))?;
            let post_manually = perm
                .ask(|p| {
                    let v = view(&call, p, &rows.base);
                    let av = AssignmentView {
                        view: &v,
                        rows: &rows,
                        encryption_key: &ek,
                        jwt_key: jk,
                    };
                    assignment_post_manually(&av, asg_row)
                })
                .await?;
            let hidden = post_manually && sub_basic.posted_at.is_none() && is_admin_in_ctx;
            let author_name = sdb::find_active_user_short_name(pool, viewer).await?;

            sdb::insert_submission_comment(
                pool,
                sub_id,
                ctx.course.id,
                asg.root_account_id,
                viewer,
                author_name.as_deref(),
                text_comment,
                hidden,
                asg.anonymous_peer_reviews,
                now,
            )
            .await?;
            if !hidden {
                sdb::refresh_submission_comments_count(pool, sub_id).await?;
            }

            if viewer != target_uid {
                let content_posted = if post_manually {
                    sub_basic.posted_at.is_some()
                } else {
                    true
                };
                sdb::participate_submission(
                    pool,
                    sub_id,
                    ctx.course.id,
                    target_uid,
                    asg.root_account_id,
                    "comment",
                    "unread",
                    content_posted,
                    now,
                )
                .await?;
            }

            return render_updated_submission_json(&call, &ctx, asg.id, sub_id, is_anon).await;
        }
    }

    Err(Fallback(if is_anon {
        "submissions_api#update_anonymous grading/complex write"
    } else {
        "submissions_api#update grading/complex write"
    }))
}

async fn render_updated_submission_json(
    call: &Call,
    ctx: &super::CourseOrSection,
    asg_id: i64,
    sub_id: i64,
    anonymize_user_id: bool,
) -> Outcome {
    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let raw_inc = includes_param(&call.params);
    let mut includes = vec!["submission_comments".to_string()];
    for opt in ["visibility", "sub_assignment_submissions", "peer_review_submissions"] {
        if has_str(&raw_inc, opt) {
            includes.push(opt.to_string());
        }
    }
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg_id],
        submissions: vec![sub_id],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg_id],
        include_comments: true,
        include_attachments: true,
        viewer: Some(viewer),
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root).await?;
    let rows = if extras.extra_user_ids.is_empty() {
        tmp_rows
    } else {
        let mut need2 = need;
        need2.users = extras.extra_user_ids.iter().copied().collect();
        AssignmentRows::load(pool, &need2, domain_root, now).await?
    };

    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;
    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;

    let mut all_inc = includes.clone();
    all_inc.retain(|s| s != "submission_comments");

    let mut obj = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let (mut main, _) = full_submission_json(
                &av,
                &extras,
                &SubmissionArgs {
                    submission: sub_id,
                    assignment: asg_id,
                    includes: &includes,
                    response_fields: None,
                    exclude_response_fields: &[],
                    anonymize_user_id,
                },
            )?;
            let (one, _) = full_submission_json(
                &av,
                &extras,
                &SubmissionArgs {
                    submission: sub_id,
                    assignment: asg_id,
                    includes: &all_inc,
                    response_fields: None,
                    exclude_response_fields: &[],
                    anonymize_user_id,
                },
            )?;
            main.insert("all_submissions".into(), Value::Array(vec![Value::Object(one)]));
            Ok::<_, canvas_serializers::Unported>(main)
        })
        .await??;

    // Preserve exact JSON object
    let _ = &mut obj;
    Ok(call.json(Value::Object(obj)))
}

// ---------------------------------------------------------------------------
// 2. `submissions#create` (API & web)
// ---------------------------------------------------------------------------

fn required_api_submission_fields(st: &str) -> Option<&'static [&'static str]> {
    match st {
        "online_text_entry" => Some(&["body"]),
        "online_url" => Some(&["url"]),
        "online_upload" => Some(&["file_ids"]),
        "media_recording" => Some(&["media_comment_id", "media_comment_type"]),
        "basic_lti_launch" => Some(&["url"]),
        "student_annotation" => Some(&["annotatable_attachment_id"]),
        _ => None,
    }
}

fn assignment_accepts_submission_type(asg_types: Option<&str>, st: &str) -> bool {
    let raw = asg_types.unwrap_or("");
    if st == "basic_lti_launch" {
        return raw.contains("online") || raw.contains("external_tool");
    }
    raw.split(',').any(|t| t.trim() == st)
}

async fn create_submission_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    is_api: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if !is_api && call.ctx.login.is_none() {
        return Err(Fallback("submissions#create web unauthenticated"));
    }
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let sub_map = match call.params.value("submission") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };
    let explicit_user_id = sub_map
        .and_then(|h| h.get("user_id"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty());
    let submission_uid = if let Some(raw_u) = explicit_user_id {
        match get_user_considering_section(&call, &ctx, raw_u).await? {
            Ok(u) => u,
            Err(r) => return Ok(r),
        }
    } else {
        viewer
    };

    let Some(asg_id) = parse_local_id(&raw_asg)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        users: vec![viewer, submission_uid],
        viewer: Some(submission_uid),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(submission_uid), domain_root);
    gscope.users.push(UserId(viewer));
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, None).await?;
    let (can_submit, can_grade) = perm
        .ask(|p| {
            let pa = &p.facts.coursework.assignments[&asg.id];
            (
                p.grants(pa, Some(UserId(submission_uid)), "submit"),
                p.grants(pa, Some(UserId(viewer)), "grade"),
            )
        })
        .await?;

    if !can_submit {
        return Ok(unauthorized(&call));
    }
    let has_submitted_at = sub_map
        .and_then(|h| h.get("submitted_at"))
        .and_then(Param::text)
        .is_some_and(|s| !s.is_empty());
    if (explicit_user_id.is_some() || has_submitted_at) && !can_grade {
        return Ok(unauthorized(&call));
    }

    if is_api {
        let st = sub_map
            .and_then(|h| h.get("submission_type"))
            .and_then(Param::text)
            .unwrap_or("");
        let Some(req_fields) = required_api_submission_fields(st) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Invalid submission[submission_type] given" }),
            )));
        };
        if !assignment_accepts_submission_type(asg.submission_types.as_deref(), st) {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Invalid submission[submission_type] given" }),
            )));
        }
        let missing = req_fields.iter().any(|f| {
            sub_map
                .and_then(|h| h.get(*f))
                .is_none()
        });
        if missing {
            let req_list: Vec<String> = req_fields.iter().map(|p| format!("submission[{p}]")).collect();
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "message": format!(
                        "Invalid parameters for submission_type {st}. Required: {}",
                        req_list.join(", ")
                    )
                }),
            )));
        }
    }

    Err(Fallback(if is_api {
        "submissions#create API submit_homework"
    } else {
        "submissions#create web submit_homework"
    }))
}

// ---------------------------------------------------------------------------
// 3. `submissions#update` (web)
// ---------------------------------------------------------------------------

async fn web_update_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_user: String,
    lang: Option<String>,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if call.ctx.login.is_none() {
        return Err(Fallback("submissions#update web unauthenticated"));
    }
    english_context(&call, &ctx.course).await?;

    let Some(asg_id) = parse_local_id(&raw_asg)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if sdb::find_active_assignment(pool, ctx.course.id, asg_id, true)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(uid) = parse_local_id(&raw_user)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    web_comment(call, ctx.course.id, asg_id, uid, wants_json).await
}

/// `submissions#update` (web) for SpeedGrader's plain-text comment by a
/// grader: `Assignment#update_submission` -> `Submission#add_comment`, then
/// the legacy `Submission#as_json` list. Anything else goes to Rails.
async fn web_comment(call: Call, course_id: i64, asg_id: i64, uid: i64, wants_json: bool) -> Outcome {
    use crate::routes::speedgrader::common as sgc;
    use canvas_db::speedgrader_rows as sgdb;
    const FALLBACK: Fallback = Fallback("submissions#update web comment/submission write");

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(Param::Hash(sp)) = call.params.value("submission") else {
        return Err(Fallback("submissions#update web comment guard 1"));
    };
    // `id` is dropped when Rails rebuilds params for a non-submitter.
    let allowed = ["assignment_id", "id", "comment", "group_comment", "draft_comment", "attempt"];
    if !wants_json
        || viewer == uid
        || call.params.value("attachments").is_some()
        || sp.keys().any(|k| !allowed.contains(&k.as_str()))
        || param_bool(sp.get("group_comment"))
    {
        return Err(Fallback("submissions#update web comment params"));
    }
    let draft = param_bool(sp.get("draft_comment"));
    let comment = sp.get("comment").and_then(Param::text).unwrap_or("").trim().to_string();
    if comment.is_empty() || comment.contains('<') || comment.len() > 16_384 {
        return Err(Fallback("submissions#update web comment guard 3"));
    }
    // `@context.all_students.find(params[:id])`
    if sdb::find_course_student_user(pool, course_id, uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(asg) = sdb::find_active_assignment(pool, course_id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if asg.kind != "Assignment"
        || asg.group_category_id.is_some()
        || asg.peer_reviews
        || asg.moderated_grading
        || asg.anonymous_grading.unwrap_or(false)
        || sdb::any_notifications_exist(pool).await?
    {
        return Err(Fallback("submissions#update web comment guard 4"));
    }
    let Some(sga) = sgdb::assignment_by_id(pool, asg.id).await? else {
        return Err(Fallback("submissions#update web comment guard 5"));
    };
    let Some(course) = sgdb::course_by_id(pool, course_id).await? else {
        return Err(Fallback("submissions#update web comment guard 6"));
    };
    // Rails' `find_or_create_submission` runs before authorization.
    let sub_id =
        sdb::find_or_create_submission_minimal(pool, course_id, asg.id, uid, asg.root_account_id, now)
            .await?;
    let Some(sub) = sgdb::find_submission_by_id(pool, sub_id).await? else {
        return Err(Fallback("submissions#update web comment guard 7"));
    };
    if sub.submission_type.as_deref() == Some("online_quiz")
        || sub.attachment_ids.as_deref().is_some_and(|s| !s.trim().is_empty())
    {
        return Err(Fallback("submissions#update web comment guard 8"));
    }

    // `authorized_action(@submission, @current_user, :comment)` and the
    // grade right `filter_attributes_for_user` keys on.
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg.id],
        submissions: vec![sub_id],
        users: vec![viewer, uid],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let domain_root = call.ctx.domain_root_account.id;
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let asg_row = &rows.assignments[&asg.id];
    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let (can_comment, can_grade, can_read, admin, post_manually) = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView { view: &v, rows: &rows, encryption_key: &ek, jwt_key: jk };
            let me = Some(UserId(viewer));
            let sf = &p.facts.coursework.submissions[&sub_id];
            let c = &p.facts.courses[&CourseId(course_id)];
            (
                p.grants(sf, me, "comment"),
                p.grants(sf, me, "grade"),
                p.grants(sf, me, "read"),
                p.grants(c, me, "manage_grades") || p.grants(c, me, "read_as_admin"),
                assignment_post_manually(&av, asg_row),
            )
        })
        .await?;
    if !(can_comment && can_grade && can_read && admin) {
        return Err(Fallback("submissions#update web comment not grader"));
    }
    // `comment_causes_posting?` would post the submission (post_submissions).
    // (Drafts too: auto-policy `hidden` needs graded_or_resubmitted_without_posting?.)
    if sub.posted_at.is_none() && !post_manually {
        return Err(Fallback("submissions#update web comment would post submission"));
    }
    let hidden = post_manually && sub.posted_at.is_none();

    let scope = GroupScope {
        users: vec![UserId(viewer)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut sgperm = sgc::SgPerm::load(&call, &scope).await?;
    // Without `assignments_2_student` Rails drops the `attempt` key, so
    // `add_comment` stamps the submission's attempt once submitted.
    // With the flag on, Rails keeps the `attempt` key, even when absent.
    let attempt = if sgperm.course_flag(course_id, "assignments_2_student").await? {
        match sp.get("attempt").and_then(Param::text) {
            None => None,
            Some(t) => match t.trim().parse::<i32>() {
                Ok(n) if n >= 0 && n <= sub.attempt.unwrap_or(0) => Some(n),
                _ => return Err(Fallback("submissions#update web comment attempt")),
            },
        }
    } else if sub.workflow_state == "unsubmitted" {
        None
    } else {
        sub.attempt
    };

    let author_name = sdb::find_active_user_short_name(pool, viewer).await?;
    let comment_id = sdb::insert_submission_comment(
        pool, sub_id, course_id, asg.root_account_id, viewer, author_name.as_deref(), &comment, hidden,
        asg.anonymous_peer_reviews, now,
    )
    .await?;
    if attempt.is_some() {
        sdb::set_submission_comment_attempt(pool, comment_id, attempt).await?;
    }
    if draft {
        sdb::set_submission_comment_draft(pool, comment_id).await?;
    }
    if !hidden {
        sdb::refresh_submission_comments_count(pool, sub_id).await?;
    }
    // `update_participation` skips drafts.
    if !draft {
    sdb::participate_submission(
        pool, sub_id, course_id, uid, asg.root_account_id, "comment", "unread",
        if post_manually { sub.posted_at.is_some() } else { true }, now,
    )
    .await?;
    }

    // Response: `submission.as_json(json_args)` plus comments.
    let sub = sgdb::find_submission_by_id(pool, sub_id).await?.ok_or(FALLBACK)?;
    let all_comments = sgdb::all_comments_for_submissions(pool, &[sub_id]).await?;
    let anon_students = sgc::anonymize_students(pool, &sga).await?;
    let avatars = sgc::account_service_enabled(pool, course.account_id, "avatars").await?;
    let mut user_ids = vec![viewer, uid];
    user_ids.extend(all_comments.iter().filter_map(|c| c.author_id));
    let users_by_id =
        sgc::map_by_id(sgdb::users_by_ids(pool, &sgc::unique_i64s(user_ids)).await?, |u| u.id);
    let student_anon = HashMap::from([(sub.user_id, sub.anonymous_id.clone())]);
    let grader_anon = HashMap::new();
    let comments_json = sgperm
        .ask(|p| {
            let visible = sgc::filter_visible_comments(p, &sga, &sub, &all_comments, viewer);
            sgc::anonymous_moderated_submission_comments_json(
                p, &sga, &visible, viewer, avatars, anon_students, &ek, &student_anon, &grader_anon,
                &users_by_id,
            )
        })
        .await?;
    let use_body_wc = sgperm.site_admin_flag("use_body_word_count").await?;
    let mut obj = crate::routes::speedgrader::submission_attrs_map(&sub);
    let entered_score = match (sub.score, sub.points_deducted) {
        (Some(s), Some(d)) => Some(s + d),
        (s, _) => s,
    };
    let entered_grade = if sub.points_deducted.is_some_and(|d| d > 0.0) {
        entered_score.map(crate::routes::speedgrader::format_points_grade)
    } else {
        sub.grade.clone()
    };
    obj.insert("attachments".into(), json!([]));
    obj.insert("entered_score".into(), entered_score.map_or(Value::Null, sgc::json_f64));
    obj.insert("entered_grade".into(), json!(entered_grade));
    obj.insert(
        "word_count".into(),
        json!(crate::routes::speedgrader::submission_word_count(&sub, use_body_wc)),
    );
    obj.insert("submission_comments".into(), Value::Array(comments_json));
    let mut res = call.enc.render(StatusCode::CREATED, json!([{ "submission": obj }]));
    let location = format!("{}/courses/{course_id}/gradebook", call.origin);
    res.headers_mut().insert(
        axum::http::header::LOCATION,
        axum::http::HeaderValue::from_str(&location).map_err(|_| FALLBACK)?,
    );
    Ok(res)
}
