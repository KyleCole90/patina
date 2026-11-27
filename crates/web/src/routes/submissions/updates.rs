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
use canvas_db::submissions_grading::{self as sg, GradeError, GradeStudentOpts, StatusStickerOpts};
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

/// Ruby truthiness for a request param (`nil` and `false` are falsy; `""`, `"0"`, `"1"`, `true`, numbers are truthy).
fn param_ruby_truthy(p: Option<&Param>) -> bool {
    !matches!(p, None | Some(Param::Null) | Some(Param::Bool(false)))
}

fn grade_error_to_outcome(call: &Call, err: GradeError) -> Outcome {
    match err {
        GradeError::BadRequest(msg) | GradeError::Forbidden(msg) => Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": msg }),
        ))),
        GradeError::NotFound => Ok(call.error(ApiError::NotFound)),
        GradeError::Fallback(r) => Err(Fallback(r)),
        GradeError::Db(e) => Err(Fallback::from(e)),
    }
}

fn parse_i64_param(p: Option<&Param>) -> Option<i64> {
    let t = p.and_then(Param::text)?.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(n) = t.parse::<i64>() {
        return Some(n);
    }
    t.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f as i64)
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

    // Feature flag helper scope for peer review / checkpoints checks
    let flag_gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        accounts: vec![AccountId(ctx.course.account_id)],
        ..GroupScope::default()
    };
    let mut flag_perm = SubPerm::load(&call, &flag_gscope, &Default::default(), None).await?;
    let peer_review_enabled = flag_perm
        .course_feature_enabled(ctx.course.id, "peer_review_allocation_and_grading")
        .await?;
    let discussion_checkpoints_enabled = flag_perm
        .ask(|p| p.feature_enabled(AccountId(ctx.course.account_id), "discussion_checkpoints"))
        .await?;

    // `update_anonymous` uses `AbstractAssignment.assignment_scope_for_context(@context).active`,
    // which hides `PeerReviewSubAssignment` when the feature flag is off (404).
    if is_anon && asg.kind == "PeerReviewSubAssignment" && !peer_review_enabled {
        return Ok(call.error(ApiError::NotFound));
    }

    // `update` validates `peer_review_direct?` with 422 JSON errors.
    if asg.kind == "PeerReviewSubAssignment" {
        let Some(parent_id) = asg.parent_assignment_id else {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": [{ "message": "This peer review sub assignment does not have a parent assignment" }] }),
            )));
        };
        let Some(parent) = sdb::find_active_assignment(pool, ctx.course.id, parent_id, false).await?
        else {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": [{ "message": "This peer review sub assignment does not have a parent assignment" }] }),
            )));
        };
        if !peer_review_enabled {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": [{ "message": "Peer review allocation and grading feature is not enabled for this course" }] }),
            )));
        }
        if !parent.peer_reviews {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "errors": [{ "message": "This assignment does not have peer reviews enabled" }] }),
            )));
        }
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

    // Moderated grading unpublished guard (`submissions_api_controller.rb:886`)
    let is_provisional = sub_param.is_some_and(|sp| param_bool(sp.get("provisional")));
    let is_final = sub_param.is_some_and(|sp| param_bool(sp.get("final")));
    if let Some(sp) = sub_param {
        let has_posted_grade = param_ruby_truthy(sp.get("posted_grade"));
        if has_posted_grade
            && !is_provisional
            && asg.moderated_grading
            && asg.grades_published_at.is_none()
        {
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

    // Load assignment & existing submission (including deleted!) for visibility + Submission policy
    let existing_any = sg::load_submission_any_state(pool, asg.id, target_uid).await?;
    let assigned = existing_any
        .as_ref()
        .is_some_and(|s| s.workflow_state != "deleted");
    let existing_active_id = existing_any
        .as_ref()
        .filter(|s| s.workflow_state != "deleted")
        .map(|s| s.id);

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        submissions: existing_active_id.into_iter().collect(),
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

    let synth_wf = existing_any
        .as_ref()
        .map(|s| s.workflow_state.clone())
        .unwrap_or_else(|| "unsubmitted".into());
    let synth_sub = PolicySubmission {
        id: existing_any.as_ref().map(|s| s.id).unwrap_or(0),
        assignment_id: asg.id,
        course_id: CourseId(ctx.course.id),
        user_id: UserId(target_uid),
        workflow_state: synth_wf,
        submission_type: existing_any.as_ref().and_then(|s| s.submission_type.clone()),
        score: existing_any.as_ref().and_then(|s| s.score),
        submitted_at: existing_any.as_ref().and_then(|s| s.submitted_at),
        graded_at: existing_any.as_ref().and_then(|s| s.graded_at),
        posted_at: existing_any.as_ref().and_then(|s| s.posted_at),
        excused: existing_any.as_ref().and_then(|s| s.excused).unwrap_or(false),
        grade_matches_current_submission: existing_any
            .as_ref()
            .and_then(|s| s.grade_matches_current_submission),
        grader_id: existing_any.as_ref().and_then(|s| s.grader_id).map(UserId),
        grading_period_id: existing_any.as_ref().and_then(|s| s.grading_period_id),
        turnitin_data: Settings::default(),
    };

    let (
        visible_to_target,
        is_published,
        can_grade,
        can_comment,
        is_admin_in_ctx,
        grader_is_account_admin,
        post_manually,
    ) = perm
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
            let sub_fact = existing_active_id
                .and_then(|id| p.facts.coursework.submissions.get(&id))
                .unwrap_or(&synth_sub);
            let grd = p.grants(sub_fact, me, "grade");
            let cmt = p.grants(sub_fact, me, "comment");
            let adm = p.grants(c, me, "manage_grades") || p.grants(c, me, "read_as_admin");
            let acct_adm = crate::routes::speedgrader::common::course_account_membership_allows(
                p,
                c,
                UserId(viewer),
                None,
            );
            let pm = assignment_post_manually(&av, asg_row);
            (vis, pa.published(), grd, cmt, adm, acct_adm, pm)
        })
        .await?;

    // `unless @assignment.assigned?(@user) || @assignment.students_with_visibility.include?(@user)`
    if !(assigned || visible_to_target) {
        return Ok(unauthorized(&call));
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

    // Bail out on unported complex features BEFORE mutating DB
    if has_rubric {
        return Err(Fallback("submissions_api#update rubric_assessment"));
    }
    if is_provisional || is_final {
        return Err(Fallback("submissions_api#update provisional/final grading"));
    }
    if asg.moderated_grading && asg.grades_published_at.is_none() {
        return Err(Fallback("submissions_api#update moderated unpublished"));
    }
    if let Some(cp) = comment_param {
        let has_files = cp.get("file_ids").is_some_and(|v| !matches!(v, Param::Null));
        let has_media = cp
            .get("media_comment_id")
            .and_then(Param::text)
            .is_some_and(|s| !s.is_empty());
        let text_comment = cp.get("text_comment").and_then(Param::text).unwrap_or("");
        if has_files || has_media || text_comment.contains('<') || text_comment.len() > 16_384 {
            return Err(Fallback("submissions_api#update complex comment"));
        }
    }
    let raw_inc = includes_param(&call.params);
    if has_str(&raw_inc, "peer_review_submissions") {
        return Err(Fallback("submissions_api#update peer_review_submissions include"));
    }
    let is_discussion_topic = asg
        .submission_types
        .as_deref()
        .is_some_and(|t| t.contains("discussion_topic"));
    if is_discussion_topic {
        if let Some((_, Some(_), _)) =
            canvas_db::submissions_checkpoints::assignment_root_topic(pool, asg.id).await?
        {
            return Err(Fallback("submissions_api#update group discussion topic"));
        }
    }
    if let Some(ref ex) = existing_any {
        if ex.media_comment_id.is_some() {
            return Err(Fallback("submissions_api#update media submission"));
        }
        if ex.turnitin_data.as_deref().is_some_and(|t| {
            let trimmed = t.trim();
            !trimmed.is_empty() && trimmed != "{}" && trimmed != "--- {}"
        }) {
            return Err(Fallback("submissions_api#update turnitin submission"));
        }
    }

    // Parse `submission` params mirroring `SubmissionsApiController#update:908-941`
    let grade_raw = sub_param.and_then(|sp| sp.get("posted_grade"));
    let excuse_raw = sub_param.and_then(|sp| sp.get("excuse"));
    let grade_truthy = param_ruby_truthy(grade_raw);
    let excuse_truthy = param_ruby_truthy(excuse_raw);

    let has_lps = sub_param.is_some_and(|sp| sp.contains_key("late_policy_status"));
    let lps_val = sub_param
        .and_then(|sp| sp.get("late_policy_status"))
        .and_then(Param::text);
    let has_custom_status = sub_param.is_some_and(|sp| sp.contains_key("custom_grade_status_id"));
    let custom_status_param = sub_param.and_then(|sp| sp.get("custom_grade_status_id"));
    let has_slo = sub_param.is_some_and(|sp| sp.contains_key("seconds_late_override"));
    let slo_val = parse_i64_param(sub_param.and_then(|sp| sp.get("seconds_late_override")));
    let has_sticker = sub_param.is_some_and(|sp| sp.contains_key("sticker"));
    let sticker_val = sub_param
        .and_then(|sp| sp.get("sticker"))
        .and_then(Param::text);

    let sub_assignment_tag = if discussion_checkpoints_enabled {
        call.params
            .value("sub_assignment_tag")
            .and_then(Param::text)
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let prefer_points_over_scheme = param_bool(call.params.value("prefer_points_over_scheme"));

    let existing_has_submission = existing_any
        .as_ref()
        .is_some_and(|s| s.submission_type.is_some());
    let existing_sub_type = existing_any
        .as_ref()
        .and_then(|s| s.submission_type.as_deref());
    let req_sub_type = sub_param
        .and_then(|sp| sp.get("submission_type"))
        .and_then(Param::text);
    let (override_sub_type, override_url) = match req_sub_type {
        Some("basic_lti_launch")
            if !existing_has_submission || existing_sub_type == Some("basic_lti_launch") =>
        {
            (
                Some("basic_lti_launch"),
                sub_param.and_then(|sp| sp.get("url")).and_then(Param::text),
            )
        }
        Some("ams") if !existing_has_submission => (Some("ams"), None),
        _ => (None, None),
    };

    // Validate `custom_grade_status_id` up front if present (404 if not found)
    let resolved_custom_status = if has_custom_status {
        let Some(cs_id) = parse_i64_param(custom_status_param) else {
            return Ok(call.error(ApiError::NotFound));
        };
        let Some(found) =
            sg::find_active_custom_grade_status(pool, ctx.course.root_account_id, cs_id).await?
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        Some(found)
    } else {
        None
    };

    // Check `GradeError`: cannot simultaneously grade and excuse
    let excuse_bool = param_bool(excuse_raw);
    if excuse_bool && grade_truthy {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Cannot simultaneously grade and excuse an assignment" }),
        )));
    }

    // Validate `notifications` before any mutation if we're going to write comments
    if comment_param.is_some() && sdb::any_notifications_exist(pool).await? {
        return Err(Fallback("submissions_api#update notifications"));
    }

    // Step 1: `grade_student` when `submission[:grade] || submission[:excuse]`
    let mut graded_just_now = false;
    let mut all_sub_ids: Vec<i64> = if grade_truthy || excuse_truthy {
        let grade_str = if grade_truthy {
            grade_raw.and_then(Param::text)
        } else {
            None
        };
        let opts = GradeStudentOpts {
            grader_id: viewer,
            grade: grade_str,
            score: None,
            excuse: Some(excuse_bool),
            prefer_points_over_scheme,
            sub_assignment_tag,
            submission_type: override_sub_type,
            url: override_url,
            body: None,
            post_manually,
            discussion_checkpoints_enabled,
            grader_is_account_admin,
            request_id: "MISSING",
        };
        match sg::grade_student(pool, asg.id, target_uid, &opts, now).await {
            Ok(ids) => {
                graded_just_now = true;
                ids
            }
            Err(e) => return grade_error_to_outcome(&call, e),
        }
    } else {
        let sub = sg::find_or_create_submission_full(
            pool,
            ctx.course.id,
            asg.id,
            target_uid,
            asg.root_account_id,
            now,
        )
        .await?;
        vec![sub.id]
    };

    // Step 2: Status (`late_policy_status`, `seconds_late_override`, `custom_grade_status_id`) & `sticker`
    let submission_status_changed = has_lps || has_slo || has_custom_status;
    if submission_status_changed || has_sticker {
        let grade_group_students = !(asg.grade_group_students_individually || excuse_bool);
        if grade_group_students && asg.group_category_id.is_some() {
            let (_, students) =
                sg::group_students(pool, ctx.course.id, asg.group_category_id, target_uid).await?;
            let mut group_sub_ids = Vec::with_capacity(students.len());
            for uid in students {
                let s = sg::find_or_create_submission_full(
                    pool,
                    ctx.course.id,
                    asg.id,
                    uid,
                    asg.root_account_id,
                    now,
                )
                .await?;
                group_sub_ids.push(s.id);
            }
            all_sub_ids = group_sub_ids;
        }

        let ss_opts = StatusStickerOpts {
            grader_id: viewer,
            status_changed: submission_status_changed,
            custom_grade_status_id: resolved_custom_status,
            has_late_policy_status: has_lps,
            late_policy_status: lps_val,
            has_seconds_late_override: has_slo,
            seconds_late_override: slo_val,
            has_sticker,
            sticker: sticker_val,
            sub_assignment_tag,
            graded_just_now,
            post_manually,
            discussion_checkpoints_enabled,
            request_id: "MISSING",
        };
        if let Err(e) =
            sg::apply_status_and_sticker(pool, asg.id, &all_sub_ids, &ss_opts, now).await
        {
            return grade_error_to_outcome(&call, e);
        }
    }

    // Pick `@submission` for `target_uid` (critical for group assignments!)
    let target_sub_id = {
        let mut found = None;
        for &sid in &all_sub_ids {
            if let Some(s) = sg::load_submission_by_id(pool, sid).await? {
                if s.user_id == target_uid {
                    found = Some(sid);
                    break;
                }
            }
        }
        match found.or_else(|| all_sub_ids.first().copied()) {
            Some(id) => id,
            None => {
                let s = sg::find_or_create_submission_full(
                    pool,
                    ctx.course.id,
                    asg.id,
                    target_uid,
                    asg.root_account_id,
                    now,
                )
                .await?;
                all_sub_ids.push(s.id);
                s.id
            }
        }
    };

    // Step 3: Optional `comment` (`submissions_api_controller.rb:1018-1043`)
    let mut comment_caused_post = false;
    if let Some(cp) = comment_param {
        let text_comment = cp
            .get("text_comment")
            .and_then(Param::text)
            .unwrap_or("")
            .trim();
        let is_group_comment = param_bool(cp.get("group_comment"));
        let has_attempt_key = cp.contains_key("attempt");
        let explicit_attempt = parse_i64_param(cp.get("attempt")).map(|n| n as i32);

        let is_instructor =
            grader_is_account_admin || sg::is_course_instructor(pool, ctx.course.id, viewer).await?;
        let author_name = sdb::find_active_user_short_name(pool, viewer).await?;

        let (comment_group_id, comment_targets) = if !text_comment.is_empty() && is_group_comment {
            let (gid, members) =
                sg::group_students(pool, ctx.course.id, asg.group_category_id, target_uid).await?;
            let uuid = gid.map(|_| sg::generate_uuid_v4());
            let mut subs = Vec::with_capacity(members.len());
            for uid in members {
                let s = sg::find_or_create_submission_full(
                    pool,
                    ctx.course.id,
                    asg.id,
                    uid,
                    asg.root_account_id,
                    now,
                )
                .await?;
                subs.push(s);
            }
            (uuid, subs)
        } else {
            let s = sg::load_submission_by_id(pool, target_sub_id)
                .await?
                .ok_or(Fallback("submissions_api#update reload target sub"))?;
            (None, vec![s])
        };

        for sub in comment_targets {
            let resubmitted =
                sub.needs_grading() && sub.grade_matches_current_submission == Some(false);
            let hide_comments = if post_manually {
                sub.posted_at.is_none() && sub.posted_comments_at.is_none()
            } else {
                (sub.graded() || resubmitted) && sub.posted_at.is_none()
            };
            let mut hidden = hide_comments && is_admin_in_ctx;

            let causes_post =
                sub.posted_at.is_none() && !post_manually && is_instructor;
            if causes_post {
                hidden = false;
                comment_caused_post = true;
                if let Err(e) =
                    sg::post_submission_for_comment(pool, asg.id, ctx.course.id, sub.id, now).await
                {
                    return grade_error_to_outcome(&call, e);
                }
            }

            let attempt = if has_attempt_key {
                explicit_attempt
            } else if sub.workflow_state != "unsubmitted" {
                sub.attempt
            } else {
                None
            };

            if !text_comment.is_empty() {
                let cid = sdb::insert_submission_comment(
                    pool,
                    sub.id,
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
                if let Some(ref gcid) = comment_group_id {
                    sg::set_submission_comment_group_id(pool, cid, gcid).await?;
                }
                if attempt.is_some() {
                    sdb::set_submission_comment_attempt(pool, cid, attempt).await?;
                }
                if !hidden {
                    sdb::refresh_submission_comments_count(pool, sub.id).await?;
                }
                if viewer != sub.user_id {
                    let content_posted = if post_manually {
                        sub.posted_at.is_some()
                    } else {
                        true
                    };
                    sdb::participate_submission(
                        pool,
                        sub.id,
                        ctx.course.id,
                        sub.user_id,
                        asg.root_account_id,
                        "comment",
                        "unread",
                        content_posted,
                        now,
                    )
                    .await?;
                }
            }
        }
    }

    if graded_just_now
        || submission_status_changed
        || has_sticker
        || existing_active_id.is_none()
        || comment_caused_post
    {
        enqueue_submission_save_jobs(pool, ctx.course.id, &all_sub_ids, now).await?;
    }

    render_updated_submission_json(
        &call,
        &ctx,
        asg.id,
        (asg.has_sub_assignments && discussion_checkpoints_enabled) || is_discussion_topic,
        target_sub_id,
        &all_sub_ids,
        is_anon,
    )
    .await
}

/// Mirror `Submission` `after_save` delayed jobs (`app/models/submission.rb`):
/// - `touch_graders` -> `Course#clear_todo_list_cache_later(:admins)` (15s future singleton)
/// - `update_assignment` -> `Submission#context_module_action` (immediate singleton)
async fn enqueue_submission_save_jobs(
    pool: &canvas_db::PgPool,
    course_id: i64,
    sub_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::queue::OnConflict;
    use canvas_jobs::ruby::{
        PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender, enqueue, shard_id_from_default,
    };

    if sub_ids.is_empty() {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = shard_id_from_default(default_shard);
    let to_gid = |id: i64| {
        if default_shard == 0 {
            id
        } else {
            default_shard * 10_000_000_000_000 + id
        }
    };
    let mut conn = pool.acquire().await?;

    let clear_job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Course", course_id, "clear_todo_list_cache")
            .arg(RubyValue::Symbol("admins".into()))
            .sender(Sender::SelfObject),
    );
    let clear_opts = RubyOptions {
        run_at: Some(now + chrono::TimeDelta::seconds(15)),
        singleton: Some(format!("course_clear_cache_{}_admins", to_gid(course_id))),
        on_conflict: Some(OnConflict::Patient),
        shard_id,
        ..RubyOptions::default()
    };
    enqueue(&mut conn, &clear_job, &clear_opts, now)
        .await
        .map_err(|_| Fallback("submissions_api#update enqueue clear_todo_list_cache"))?;

    let mut seen = std::collections::HashSet::with_capacity(sub_ids.len());
    for &sub_id in sub_ids {
        if !seen.insert(sub_id) {
            continue;
        }
        let mod_job = RubyJob::PerformableMethod(
            PerformableMethod::on_record("Submission", sub_id, "context_module_action")
                .sender(Sender::SelfObject),
        );
        let mod_opts = RubyOptions {
            singleton: Some(format!("submission_context_module_action_{}", to_gid(sub_id))),
            on_conflict: Some(OnConflict::Patient),
            shard_id,
            ..RubyOptions::default()
        };
        enqueue(&mut conn, &mod_job, &mod_opts, now)
            .await
            .map_err(|_| Fallback("submissions_api#update enqueue context_module_action"))?;
    }
    Ok(())
}

async fn render_updated_submission_json(
    call: &Call,
    ctx: &super::CourseOrSection,
    asg_id: i64,
    preload_checkpoints: bool,
    target_sub_id: i64,
    all_sub_ids: &[i64],
    anonymize_user_id: bool,
) -> Outcome {
    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let raw_inc = includes_param(&call.params);
    let mut includes = vec!["submission_comments".to_string()];
    for opt in [
        "visibility",
        "sub_assignment_submissions",
        "peer_review_submissions",
        "group",
    ] {
        if has_str(&raw_inc, opt) {
            includes.push(opt.to_string());
        }
    }

    let mut sub_ids_to_load: Vec<i64> = all_sub_ids.to_vec();
    if !sub_ids_to_load.contains(&target_sub_id) {
        sub_ids_to_load.push(target_sub_id);
    }

    // Preload checkpoints if this is a checkpoint parent assignment
    let mut extra_asgs = vec![];
    let mut extra_subs = vec![];
    let cp_rows = if preload_checkpoints {
        let mut targets = Vec::with_capacity(sub_ids_to_load.len());
        for &sid in &sub_ids_to_load {
            if let Some(s) = sg::load_submission_by_id(pool, sid).await? {
                targets.push((asg_id, sid, s.user_id));
            }
        }
        let (cp, eas, ess) = super::checkpoints::preload(call, ctx.course.id, &targets).await?;
        extra_asgs = eas;
        extra_subs = ess;
        Some(cp)
    } else {
        None
    };

    let mut all_asgs = vec![asg_id];
    all_asgs.extend(extra_asgs);
    let mut all_load_subs = sub_ids_to_load.clone();
    all_load_subs.extend(extra_subs);

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: all_asgs,
        submissions: all_load_subs,
        viewer: Some(viewer),
        include_visibility: has_str(&includes, "visibility"),
        include_peer_review: has_str(&includes, "peer_review_submissions"),
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let extras_need = SubmissionExtrasNeed {
        submissions: sub_ids_to_load.clone(),
        assignments: vec![asg_id],
        include_comments: true,
        include_attachments: true,
        viewer: Some(viewer),
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root).await?;
    let mut rows = if extras.extra_user_ids.is_empty() {
        tmp_rows
    } else {
        let mut need2 = need;
        need2.users = extras.extra_user_ids.iter().copied().collect();
        AssignmentRows::load(pool, &need2, domain_root, now).await?
    };
    if let Some(cp) = cp_rows {
        super::checkpoints::finish(&mut rows, cp);
    }

    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;
    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;

    let mut all_inc = includes.clone();
    all_inc.retain(|s| s != "submission_comments");

    let obj = perm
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
                    submission: target_sub_id,
                    assignment: asg_id,
                    includes: &includes,
                    response_fields: None,
                    exclude_response_fields: &[],
                    anonymize_user_id,
                },
            )?;
            let mut all_arr = Vec::with_capacity(all_sub_ids.len());
            for &sid in all_sub_ids {
                let (one, _) = full_submission_json(
                    &av,
                    &extras,
                    &SubmissionArgs {
                        submission: sid,
                        assignment: asg_id,
                        includes: &all_inc,
                        response_fields: None,
                        exclude_response_fields: &[],
                        anonymize_user_id,
                    },
                )?;
                all_arr.push(Value::Object(one));
            }
            main.insert("all_submissions".into(), Value::Array(all_arr));
            Ok::<_, canvas_serializers::Unported>(main)
        })
        .await??;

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
    let (can_comment, can_grade, can_read, admin, acct_admin, post_manually) = perm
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
                sgc::course_account_membership_allows(p, c, UserId(viewer), None),
                assignment_post_manually(&av, asg_row),
            )
        })
        .await?;
    if !(can_comment && can_grade && can_read && admin) {
        return Err(Fallback("submissions#update web comment not grader"));
    }
    let mut hidden = if post_manually {
        sub.posted_at.is_none()
    } else if sub.posted_at.is_none() {
        let graded = sub.excused.unwrap_or(false)
            || (sub.score.is_some() && sub.workflow_state == "graded");
        let resubmitted = sub.submission_type.is_some()
            && sub.grade_matches_current_submission == Some(false)
            && matches!(sub.workflow_state.as_str(), "submitted" | "graded");
        graded || resubmitted
    } else {
        false
    };
    if sub.posted_at.is_none() && !post_manually && !draft {
        let is_instructor =
            acct_admin || sg::is_course_instructor(pool, course_id, viewer).await?;
        if is_instructor {
            hidden = false;
            if let Err(e) = sg::post_submission_for_comment(pool, asg.id, course_id, sub_id, now).await {
                return grade_error_to_outcome(&call, e);
            }
        }
    }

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
