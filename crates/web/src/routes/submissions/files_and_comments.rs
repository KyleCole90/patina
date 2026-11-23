//! Upload preflight (`submissions_api#create_file`, `submission_comments_api#create_file`),
//! submission comment edit/delete (`submission_comments_api#update`/`#destroy`,
//! `submission_comments#update`/`#destroy`), and named-reason fallbacks for grading/submission
//! writes that trigger score recomputation, notifications, or delayed jobs.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, assignment_post_manually, submission_comment_json,
};
use serde_json::{Value, json};

use super::{
    StudentScopeKind, SubPerm, get_user_considering_section, parse_local_id,
    resolve_course_or_section, sub_encryption_key, sub_jwt_key, unique_user_ids, value_to_boolean,
    visible_student_enrollments,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Params};
use crate::file_store::{self, LocalStore, PreflightOpts};
use crate::routes::courses::{
    Outcome, accept_language, english, english_context, require_user, unauthorized, view,
};

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn course_create_file(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        submission_create_file_action(call, Some(course_id), None, assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn section_create_file(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        submission_create_file_action(call, None, Some(section_id), assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn comment_create_file(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        comment_create_file_action(call, course_id, assignment_id, user_id, lang)
    })
    .await
}

pub(super) async fn comment_api_update(
    State(app): State<AppState>,
    Path((course_id, _asg_id, _user_id, id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        comment_api_update_action(call, course_id, id, lang)
    })
    .await
}

pub(super) async fn comment_api_destroy(
    State(app): State<AppState>,
    Path((course_id, _asg_id, _user_id, id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        comment_api_destroy_action(call, course_id, id, lang)
    })
    .await
}

pub(super) async fn web_comment_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| web_comment_update_action(call, id, lang)).await
}

pub(super) async fn web_comment_destroy(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| web_comment_destroy_action(call, id, lang)).await
}

// ---------------------------------------------------------------------------
// Named-reason fallbacks for grading/submission writes that trigger Ruby
// score recomputation, notifications, or delayed jobs.
// ---------------------------------------------------------------------------

pub(super) async fn update_fallback(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback(
            "submissions_api#update grading/comment write triggers score recomputation and notifications",
        ))
    })
    .await
}

pub(super) async fn update_anonymous_fallback(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback(
            "submissions_api#update_anonymous grading write triggers score recomputation and notifications",
        ))
    })
    .await
}

pub(super) async fn bulk_update_fallback(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback("submissions_api#bulk_update enqueues Ruby delayed job"))
    })
    .await
}

pub(super) async fn course_create_submission(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback(
            "submissions#create submit_homework triggers notifications and score recomputation",
        ))
    })
    .await
}

pub(super) async fn section_create_submission(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback(
            "submissions#create submit_homework triggers notifications and score recomputation",
        ))
    })
    .await
}

pub(super) async fn annotation_notification_fallback(
    State(app): State<AppState>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |_call| async {
        Err::<Response, Fallback>(Fallback(
            "submission_comments_api#annotation_notification sends broadcast notifications",
        ))
    })
    .await
}

// ---------------------------------------------------------------------------
// 1. `submissions_api#create_file`
// ---------------------------------------------------------------------------

fn infer_file_extension(params: &Params) -> Option<String> {
    for key in ["name", "filename", "url"] {
        if let Some(v) = params.get(key) {
            let candidate = if key == "url" {
                v.split('?').next().unwrap_or(v).rsplit('/').next().unwrap_or(v)
            } else {
                v
            };
            if let Some((_, ext)) = candidate.rsplit_once('.') {
                if !ext.is_empty() {
                    return Some(ext.to_ascii_lowercase());
                }
            }
        }
    }
    if let Some(ct) = params.get("content_type") {
        let ext = match ct.split(';').next().unwrap_or(ct).trim() {
            "text/plain" => Some("txt"),
            "text/html" => Some("html"),
            "application/pdf" => Some("pdf"),
            "image/png" => Some("png"),
            "image/jpeg" => Some("jpg"),
            "image/gif" => Some("gif"),
            "application/zip" => Some("zip"),
            "application/msword" => Some("doc"),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Some("docx"),
            _ => None,
        };
        if let Some(e) = ext {
            return Some(e.to_string());
        }
    }
    None
}

async fn submission_create_file_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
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
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    // `before_action :check_limited_access_for_students`:
    // If `allow_limited_access_for_students` is enabled on root account, let Rails check it.
    let gscope0 = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm0 = SubPerm::load(&call, &gscope0, &CourseworkScope::default(), None).await?;
    let limited_flag = perm0
        .ask(|p| {
            p.feature_enabled(
                AccountId(ctx.course.root_account_id),
                "allow_limited_access_for_students",
            )
        })
        .await?;
    if limited_flag {
        return Err(Fallback("submissions#create_file limited_access_for_students"));
    }

    let Some(asg_id) = parse_local_id(&raw_asg)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_uid = match get_user_considering_section(&call, &ctx, &raw_user).await? {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };

    // Check `allowed_extensions`
    if let Some(raw_exts) = asg.allowed_extensions.as_deref() {
        let allowed: Vec<String> = raw_exts
            .split(',')
            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if !allowed.is_empty() {
            let Some(ext) = infer_file_extension(&call.params) else {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "unable to find extension" }),
                )));
            };
            if !allowed.iter().any(|a| a == &ext) {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "filetype not allowed" }),
                )));
            }
        }
    }

    // Determine required permission on `@assignment`
    let has_online_upload = asg
        .submission_types
        .as_deref()
        .is_some_and(|st| st.split(',').any(|t| t.trim() == "online_upload"));
    let needed_perm = if target_uid != viewer {
        Some("grade")
    } else if has_online_upload {
        Some("submit")
    } else {
        None
    };

    let Some(perm_name) = needed_perm else {
        return Ok(unauthorized(&call));
    };

    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(target_uid)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let authorized = perm
        .ask(|p| {
            p.facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, Some(UserId(viewer)), perm_name))
        })
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    // Notice `submit_assignment` param (defaults to true in Rails).
    // When `submit_assignment` is true and `assignment` is passed to `api_attachment_preflight`,
    // `upload_params` in Canvas includes `submit_assignment` or attaches on `create_success`?
    // Let's check: `api_attachment_preflight` creates the Attachment in `@user.submissions_folder(@context)`.
    // Only if `submit_assignment` is explicitly passed or `assignment` triggers auto-submit on success,
    // wait: `file_store::preflight` sets `context_type: "User", context_id: target_uid, default_folder_id`.
    let submit_assignment = call
        .params
        .get("submit_assignment")
        .map_or(true, |v| value_to_boolean(Some(v)));
    if submit_assignment && call.params.get("url").is_some() {
        return Err(Fallback("submissions#create_file url upload"));
    }

    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let course_name = sdb::course_name(pool, ctx.course.id)
        .await?
        .unwrap_or_else(|| "Course".to_string());
    let folder_id = sdb::ensure_user_submissions_folder(
        pool,
        target_uid,
        ctx.course.id,
        &course_name,
        now,
    )
    .await?;

    let opts = PreflightOpts {
        context_type: "User",
        context_id: target_uid,
        root_account_id: asg.root_account_id,
        user_id: Some(target_uid),
        default_folder_id: folder_id,
        check_quota: false,
        temporary: false,
        file_param: None,
        usage_rights_required: false,
    };
    let outcome = file_store::preflight(&call, &store, &opts, None).await?;
    Ok(outcome.response)
}

// ---------------------------------------------------------------------------
// 2. `submission_comments_api#create_file`
// ---------------------------------------------------------------------------

async fn comment_create_file_action(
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

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    let Some(asg_id) = parse_local_id(&raw_asg)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let target_uid = super::parse_user_id_param(&call, &raw_user)?;

    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(target_uid)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let (can_attach, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let ok = p
                .facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, me, "attach_submission_comment_files"));
            let adm = p.grants(c, me, "read_as_admin") || p.grants(c, me, "manage_admin_users");
            (ok, adm)
        })
        .await?;

    // `@user = api_find(@context.students_visible_to(@current_user, include: :inactive), params[:user_id])`
    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let vis = visible_student_enrollments(
        &all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Accepted {
            include_inactive: true,
            include_completed: false,
        },
    );
    let vis_ids = unique_user_ids(&vis);
    if !vis_ids.contains(&target_uid) {
        return Ok(call.error(ApiError::NotFound));
    }

    if !can_attach {
        return Ok(unauthorized(&call));
    }

    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let opts = PreflightOpts {
        context_type: "Assignment",
        context_id: asg.id,
        root_account_id: asg.root_account_id,
        user_id: Some(viewer),
        default_folder_id: None,
        check_quota: false,
        temporary: false,
        file_param: None,
        usage_rights_required: false,
    };
    let outcome = file_store::preflight(&call, &store, &opts, None).await?;
    Ok(outcome.response)
}

// ---------------------------------------------------------------------------
// 3. `submission_comments_api#update` & `#destroy`
// ---------------------------------------------------------------------------

async fn comment_api_update_action(
    call: Call,
    raw_course: String,
    raw_id: String,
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
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let Some(cid) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(comment) = sdb::submission_comment_by_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub_id) = comment.submission_id else {
        return Err(Fallback("submission_comment missing submission_id"));
    };

    // Load submission + assignment to check policy (`SubmissionComment#set_policy` :update)
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        submissions: vec![sub_id],
        users: comment.author_id.into_iter().collect(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let sub = &rows.submissions[&sub_id];
    let asg = &rows.assignments[&sub.assignment_id];

    // Check `auditable?` (anonymous/moderated grading writes audit events)
    if !comment.draft && (asg.moderated_grading || asg.anonymous_grading.unwrap_or(false)) {
        return Err(Fallback("submission_comment auditable update"));
    }

    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;
    let can_update = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(asg.context_id)];
            let me = Some(UserId(viewer));
            let is_author = comment.author_id == Some(viewer);
            (is_author && comment.draft) || (is_author && p.grants(c, me, "manage_grades"))
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    // If new comment text contains HTML tags, hand to Rails for `CanvasSanitize`.
    let new_text = call.params.get("comment");
    if new_text.is_some_and(|t| t.contains('<') || t.len() > 16_384) {
        return Err(Fallback("submission_comment html sanitization"));
    }
    if comment.group_comment_id.is_some() {
        return Err(Fallback("submission_comment group_comment update"));
    }

    let mut updated = comment.clone();
    if let Some(txt) = new_text {
        let changed = comment.comment.as_deref() != Some(txt);
        let set_edited = changed && comment.comment.as_deref().is_some_and(|s| !s.is_empty());
        sdb::update_submission_comment(pool, cid, Some(txt), None, set_edited, now).await?;
        updated.comment = Some(txt.to_string());
        if set_edited {
            updated.edited_at = Some(now);
        }
    }

    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg.id],
        extra_comments: vec![cid],
        include_attachments: true,
        viewer: Some(viewer),
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &rows.submissions, domain_root).await?;
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let mut perm2 = SubPerm::load(&call, &gs, &cw, Some(&fscope)).await?;
    let out = perm2
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            submission_comment_json(&av, &extras, &updated, sub, asg, false)
        })
        .await??;

    Ok(call.json(Value::Object(out)))
}

async fn comment_api_destroy_action(
    call: Call,
    raw_course: String,
    raw_id: String,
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
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let Some(cid) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(comment) = sdb::submission_comment_by_id(pool, cid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(sub_id) = comment.submission_id else {
        return Err(Fallback("submission_comment missing submission_id"));
    };

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        submissions: vec![sub_id],
        users: comment.author_id.into_iter().collect(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let sub = &rows.submissions[&sub_id];
    let asg = &rows.assignments[&sub.assignment_id];

    let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;
    let can_delete = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(asg.context_id)];
            let me = Some(UserId(viewer));
            let is_author = comment.author_id == Some(viewer);
            (is_author && comment.draft) || p.grants(c, me, "manage_grades")
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    // `submission_comments_api#destroy` renders `anonymous_moderated_submission_comments_json`
    // (which includes `cached_attachments`, `publishable`, anonymous student/grader masking)
    // and runs `after_destroy :refresh_submission_comment_read_state` + group/audit callbacks.
    // Hand authorized deletes on anonymous/moderated/group/cached-attachment comments to Rails;
    // handle plain non-anonymous non-moderated deletes directly in Rust!
    if comment.group_comment_id.is_some()
        || asg.moderated_grading
        || asg.anonymous_grading.unwrap_or(false)
        || comment
            .cached_attachments
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty() && s.trim() != "--- []")
    {
        return Err(Fallback(
            "submission_comments_api#destroy complex comment callback",
        ));
    }

    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;

    // `Account#service_enabled?(:avatars)` is ON by default unless disabled via `-avatars`
    // or an explicit allowlist omitting `avatars`.
    let avatars_on = {
        let mut on = true;
        if let Some(allowed) = rows
            .base
            .accounts
            .get(&ctx.course.root_account_id)
            .and_then(|a| a.row.allowed_services.as_deref())
        {
            for (i, switch) in allowed.split(',').filter(|s| !s.is_empty()).enumerate() {
                let (flag, name) = match switch.as_bytes()[0] {
                    b'+' | b'-' => (&switch[..1], &switch[1..]),
                    _ => ("", switch),
                };
                if i == 0 && flag.is_empty() {
                    on = false;
                }
                if name == "avatars" {
                    on = flag != "-";
                }
            }
        }
        on
    };
    let grade_as_group = asg.group_category_id.is_some() && !asg.grade_group_students_individually;
    let display_avatars = avatars_on && !grade_as_group;

    // Build `anonymous_moderated_submission_comments_json` response before destroy
    // Attributes in table column order filtered by ANONYMOUS_MODERATED_JSON_ATTRIBUTES:
    // id, comment, author_id, author_name, group_comment_id, created_at,
    // media_comment_id, media_comment_type, cached_attachments, draft, attempt, [avatar_path], publishable
    let mut resp = serde_json::Map::new();
    resp.insert("id".into(), comment.id.into());
    resp.insert("comment".into(), comment.comment.clone().into());
    resp.insert("author_id".into(), comment.author_id.into());
    resp.insert("author_name".into(), comment.author_name.clone().into());
    resp.insert("group_comment_id".into(), comment.group_comment_id.clone().into());
    resp.insert("created_at".into(), canvas_serializers::time(comment.created_at));
    resp.insert("media_comment_id".into(), comment.media_comment_id.clone().into());
    resp.insert(
        "media_comment_type".into(),
        comment.media_comment_type.clone().into(),
    );
    resp.insert("cached_attachments".into(), json!([]));
    resp.insert("draft".into(), comment.draft.into());
    resp.insert("attempt".into(), comment.attempt.into());
    if display_avatars {
        let avatar_key = match comment.author_id {
            Some(uid) if uid != 0 => {
                let s = uid.to_string();
                let mac = canvas_core::crypto::hmac_sha1_hex(ek.as_bytes(), s.as_bytes());
                format!("{uid}-{}", &mac[..10])
            }
            _ => "0".to_string(),
        };
        resp.insert(
            "avatar_path".into(),
            Value::String(format!("/images/users/{avatar_key}")),
        );
    }
    let publishable = comment.draft && comment.author_id == Some(viewer);
    resp.insert("publishable".into(), publishable.into());

    sdb::delete_submission_comment(
        pool,
        cid,
        comment.submission_id,
        comment.hidden.unwrap_or(false),
        comment.provisional_grade_id,
    )
    .await?;

    // Refresh comment read state
    let has_unread = sdb::submission_has_unread_comments(pool, sub_id, sub.user_id).await?;
    let post_manually = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            assignment_post_manually(&av, asg)
        })
        .await?;
    let content_posted = if post_manually { sub.posted_at.is_some() } else { true };
    sdb::participate_submission(
        pool,
        sub_id,
        asg.context_id,
        sub.user_id,
        asg.root_account_id,
        "comment",
        if has_unread { "unread" } else { "read" },
        content_posted,
        now,
    )
    .await?;

    Ok(call.json(Value::Object(resp)))
}

// ---------------------------------------------------------------------------
// 4. `submission_comments#update` & `#destroy` (`PATCH/DELETE /submission_comments/:id`)
// ---------------------------------------------------------------------------

async fn web_comment_update_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    let Some(_cid) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `SubmissionCommentsController#update` can transition `draft: true -> false`
    // (which broadcasts notifications, posts submission, updates group comments).
    Err(Fallback("submission_comments#update draft/notification callbacks"))
}

async fn web_comment_destroy_action(
    call: Call,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    let Some(_cid) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `SubmissionCommentsController#destroy` uses ActiveModel::Serializers root-wrapped JSON
    // (`{ "submission_comment": ... }`) + group/audit callbacks.
    Err(Fallback("submission_comments#destroy web json response"))
}
