//! Grading/comment/submission writes and preview routes for route group `submissions`:
//! - `PUT /api/v1/{courses,sections}/:id/assignments/:asg_id/submissions/:user_id` (`submissions_api#update`)
//! - `PUT /api/v1/{courses,sections}/:id/assignments/:asg_id/anonymous_submissions/:anon_id` (`submissions_api#update_anonymous`)
//! - `POST /api/v1/{courses,sections}/:id/assignments/:asg_id/submissions` (`submissions#create` API)
//! - `POST /courses/:id/assignments/:asg_id/submissions` (`submissions#create` web)
//! - `PUT /courses/:id/assignments/:asg_id/submissions/:id` (`submissions#update` web)
//! - `GET /courses/:id/assignments/:asg_id/submissions/:id` (`submissions/previews#show`)
//! - `GET /courses/:id/assignments/:asg_id/anonymous_submissions/:anon_id` (`submissions/anonymous_previews#show`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::ids::{CourseId, UserId};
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
    api::serve_json(app, req, move |call| {
        web_update_action(call, course_id, assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn preview_show(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        preview_show_action(call, course_id, assignment_id, Some(user_id), None, lang)
    })
    .await
}

pub(super) async fn anonymous_preview_show(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        preview_show_action(call, course_id, assignment_id, None, Some(anonymous_id), lang)
    })
    .await
}

// ---------------------------------------------------------------------------
// 1. `submissions_api#update` & `#update_anonymous`
// ---------------------------------------------------------------------------

const VALID_STICKERS: &[&str] = &[
    "apple", "basketball", "bell", "book", "bookbag", "briefcase", "bus", "calendar", "chem",
    "design", "pencil", "beaker", "paintbrush", "computer", "column", "pen", "tablet", "telescope",
    "calculator", "paperclip", "composite_notebook", "scissors", "ruler", "clock", "globe", "grad",
    "gym", "mail", "microscope", "mouse", "music", "notebook", "page", "panda1", "panda2",
    "panda3", "panda4", "panda5", "panda6", "panda7", "panda8", "panda9", "presentation",
    "science", "science2", "star", "tag", "tape", "target", "trophy",
];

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
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, !is_anon).await?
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

    // Load assignment & check visibility for `target_uid`
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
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

    let (visible_to_target, can_grade, can_comment, is_admin_in_ctx) = perm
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
            let grd = p.grants(pa, me, "grade");
            let cmt = grd || viewer == target_uid || p.grants(c, me, "manage_grades");
            let adm = p.grants(c, me, "manage_grades") || p.grants(c, me, "read_as_admin");
            (vis, grd, cmt, adm)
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
        if asg.peer_reviews || asg.group_category_id.is_some() {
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
            let author_name = sdb::find_active_user_name(pool, viewer)
                .await?
                .map(|(_, n)| n);

            sdb::insert_submission_comment(
                pool,
                sub_id,
                ctx.course.id,
                asg.root_account_id,
                viewer,
                author_name.as_deref(),
                text_comment,
                hidden,
                now,
            )
            .await?;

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

    // Fast path 2: sticker-only update (no grade, excuse, late_policy_status, rubric, comment, group)
    if let Some(sp) = sub_param {
        let only_sticker = !has_rubric
            && comment_param.is_none()
            && sp.contains_key("sticker")
            && !sp.contains_key("posted_grade")
            && !sp.contains_key("excuse")
            && !sp.contains_key("late_policy_status")
            && !sp.contains_key("seconds_late_override")
            && !sp.contains_key("custom_grade_status_id")
            && !sp.contains_key("submission_type")
            && !param_bool(sp.get("provisional"))
            && asg.group_category_id.is_none()
            && !asg.moderated_grading
            && !asg.anonymous_grading.unwrap_or(false)
            && !call.params.has("sub_assignment_tag");
        if only_sticker {
            let sticker_val = match sp.get("sticker") {
                None | Some(Param::Null) => None,
                Some(p) => match p.text() {
                    None | Some("") => None,
                    Some(s) if VALID_STICKERS.contains(&s) => Some(s),
                    Some(_) => {
                        return Err(Fallback("submissions_api#update invalid sticker validation"));
                    }
                },
            };
            let sub_id = sdb::find_or_create_submission_minimal(
                pool,
                ctx.course.id,
                asg.id,
                target_uid,
                asg.root_account_id,
                now,
            )
            .await?;
            sdb::update_submission_sticker(pool, sub_id, sticker_val, now).await?;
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
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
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
    let Some(_uid) = parse_local_id(&raw_user)? else {
        return Ok(call.error(ApiError::NotFound));
    };

    Err(Fallback("submissions#update web comment/submission write"))
}

// ---------------------------------------------------------------------------
// 4. `submissions/previews#show` & `submissions/anonymous_previews#show`
// ---------------------------------------------------------------------------

async fn preview_show_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_user: Option<String>,
    raw_anon: Option<String>,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let Some(asg_id) = parse_local_id(&raw_asg)? else {
        return Err(Fallback("submissions/previews#show non-numeric assignment id"));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Err(Fallback("submissions/previews#show missing assignment"));
    };

    let target_uid = if let Some(ref anon) = raw_anon {
        let clean = super::strip_json_suffix(anon);
        let Some(sub) = sdb::find_submission_by_anonymous_id(pool, asg.id, clean).await? else {
            return Err(Fallback("submissions/anonymous_previews#show missing submission"));
        };
        sub.user_id
    } else if let Some(ref raw_u) = raw_user {
        let Some(uid) = parse_local_id(raw_u)? else {
            return Err(Fallback("submissions/previews#show non-numeric user id"));
        };
        uid
    } else {
        return Err(Fallback("submissions/previews#show missing id"));
    };

    // Quiz redirect fast path (`PreviewsBaseController#redirect?`)
    if let Some(quiz_id) = asg.quiz_id {
        let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
        let is_student = all_enrolls.iter().any(|e| {
            e.user_id == viewer
                && matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive" | "completed")
        });
        let is_instructor = all_enrolls.iter().any(|e| {
            e.user_id == viewer
                && matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")
                && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
        });
        let current_user_is_student = is_student && !is_instructor;
        if current_user_is_student && viewer == target_uid && !asg.anonymous_grading.unwrap_or(false) {
            let loc = format!(
                "{}/courses/{}/quizzes/{quiz_id}?headless=1",
                call.origin, ctx.course.id
            );
            return Ok(crate::redirect::found(&loc));
        }
    }

    Err(Fallback(if raw_anon.is_some() {
        "submissions/anonymous_previews#show html view"
    } else {
        "submissions/previews#show html view"
    }))
}
