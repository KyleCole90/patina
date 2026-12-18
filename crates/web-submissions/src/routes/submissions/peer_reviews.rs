//! `PeerReviewsApiController`:
//! - `GET /api/v1/{courses,sections}/:id/assignments/:assignment_id/peer_reviews`
//! - `GET /api/v1/{courses,sections}/:id/assignments/:assignment_id/submissions/:submission_id/peer_reviews`
//! - `POST /api/v1/{courses,sections}/:id/assignments/:assignment_id/submissions/:submission_id/peer_reviews`
//! - `DELETE /api/v1/{courses,sections}/:id/assignments/:assignment_id/submissions/:submission_id/peer_reviews`
//! - `POST /api/v1/courses/:course_id/assignments/:assignment_id/allocate`

use std::collections::{BTreeSet, HashMap};
use chrono::NaiveDateTime;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, assessment_request_json,
};
use serde_json::{Value, json};

use super::{
    StudentScopeKind, SubPerm, has_str, includes_param, parse_local_id, resolve_course_or_section,
    sub_encryption_key, sub_jwt_key, unique_user_ids, visible_student_enrollments,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{
    Outcome, accept_language, english, english_context, require_user, unauthorized, view,
};

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn course_index(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(call, Some(course_id), None, assignment_id, None, lang)
    })
    .await
}

pub(super) async fn section_index(
    State(app): State<AppState>,
    Path((section_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(call, None, Some(section_id), assignment_id, None, lang)
    })
    .await
}

pub(super) async fn course_submission_index(
    State(app): State<AppState>,
    Path((course_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            Some(submission_id),
            lang,
        )
    })
    .await
}

pub(super) async fn section_submission_index(
    State(app): State<AppState>,
    Path((section_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            Some(submission_id),
            lang,
        )
    })
    .await
}

pub(super) async fn course_create(
    State(app): State<AppState>,
    Path((course_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, Some(course_id), None, assignment_id, submission_id, lang)
    })
    .await
}

pub(super) async fn section_create(
    State(app): State<AppState>,
    Path((section_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        create_action(call, None, Some(section_id), assignment_id, submission_id, lang)
    })
    .await
}

pub(super) async fn course_destroy(
    State(app): State<AppState>,
    Path((course_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        destroy_action(call, Some(course_id), None, assignment_id, submission_id, lang)
    })
    .await
}

pub(super) async fn section_destroy(
    State(app): State<AppState>,
    Path((section_id, assignment_id, submission_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        destroy_action(call, None, Some(section_id), assignment_id, submission_id, lang)
    })
    .await
}

pub(super) async fn allocate(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        allocate_action(call, course_id, assignment_id, lang)
    })
    .await
}

/// `get_course_from_section` reads `params[:section_id]`: the section route's
/// own, else a `section_id` query parameter on the course route, whose
/// section then names the course (and a missing one is a 404).
fn section_param<'a>(call: &'a Call, raw_section: Option<&'a str>) -> Option<&'a str> {
    raw_section.or_else(|| call.params.get("section_id"))
}

// ---------------------------------------------------------------------------
// 1. `peer_reviews_api#index`
// ---------------------------------------------------------------------------

async fn index_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_sub: Option<String>,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), section_param(&call, raw_section.as_deref()))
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

    let sub_filter = match raw_sub {
        Some(ref s) => Some(parse_local_id(s)?),
        None => None,
    };

    // Check `@assignment.grants_any_right?(@current_user, session, :grade)`
    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let can_grade = perm
        .ask(|p| {
            p.facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, Some(UserId(viewer)), "grade"))
        })
        .await?;

    let assessee_filter = if can_grade { None } else { Some(viewer) };
    let mut ars = sdb::assessment_requests_for_assignment(pool, asg.id, sub_filter, assessee_filter)
        .await?;
    // `AssessmentRequest.for_assignment(@assignment.id)` runs on the request's
    // shard: an assignment on another shard has no requests there.
    if canvas_core::id::GlobalId(asg.id).shard() != 0 {
        ars.clear();
    }

    if ars.is_empty() {
        return Ok(call.json(Value::Array(vec![])));
    }

    let includes = includes_param(&call.params);
    let rendered =
        render_assessment_requests(&call, ctx.course.id, asg.id, &ars, &includes, domain_root, now)
            .await?;
    Ok(call.json(Value::Array(rendered)))
}

// ---------------------------------------------------------------------------
// 2. `peer_reviews_api#create`
// ---------------------------------------------------------------------------

async fn create_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_sub: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), section_param(&call, raw_section.as_deref()))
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
    let sub_id = parse_local_id(&raw_sub)?;
    let Some((_, student_id)) = sdb::submission_by_id_in_assignment(pool, asg.id, sub_id).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(raw_reviewer) = call.params.get("user_id") else {
        return Ok(call.error(ApiError::NotFound));
    };
    let reviewer_id = parse_local_id(raw_reviewer)?;

    // Check `peer_review_assets`: both reviewer & student must be in `students_visible_to(viewer)`
    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let (can_grade, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let g = p
                .facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, me, "grade"));
            let adm = p.grants(p.account(c.account), me, "read_as_admin");
            (g, adm)
        })
        .await?;

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let vis = visible_student_enrollments(
        &all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Current,
    );
    let vis_ids = unique_user_ids(&vis);
    if !vis_ids.contains(&reviewer_id) || !vis_ids.contains(&student_id) {
        return Ok(call.error(ApiError::NotFound));
    }

    if reviewer_id == student_id {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": { "base": "Create failed" } }),
        )));
    }
    if !can_grade {
        return Ok(unauthorized(&call));
    }

    let ar = assign_peer_review_with_jobs(
        pool,
        ctx.course.id,
        &ctx.course.workflow_state,
        &asg,
        sub_id,
        student_id,
        reviewer_id,
        if call.ctx.app.test_mode { Some(crate::time_parse::request_zone(&call.ctx).await?) } else { None },
        now,
    )
    .await?;

    let includes = includes_param(&call.params);
    let rendered =
        render_assessment_requests(&call, ctx.course.id, asg.id, &[ar], &includes, domain_root, now)
            .await.map_err(Fallback::after_write)?;
    Ok(call.json(rendered.into_iter().next().unwrap_or(Value::Null)))
}

#[allow(clippy::too_many_arguments)]
async fn assign_peer_review_with_jobs(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_workflow_state: &str,
    asg: &sdb::AssignmentLookup,
    reviewee_sub_id: i64,
    reviewee_user_id: i64,
    reviewer_user_id: i64,
    inline_zone: Option<crate::routes::calendar::tz::CalTz>,
    now: chrono::NaiveDateTime,
) -> Result<sdb::AssessmentRequestRow, Fallback> {
    let reviewer_sub_id = sdb::find_or_create_submission_minimal(
        pool,
        course_id,
        asg.id,
        reviewer_user_id,
        asg.root_account_id,
        now,
    )
    .await?;
    let rubric_assoc_id = sdb::active_rubric_association_id_for_assignment(pool, asg.id).await?;
    let pr_sub_id = if asg.peer_reviews {
        sdb::peer_review_sub_assignment_id(pool, asg.id).await?
    } else {
        None
    };

    // `AssessmentRequest#generate_uuid`: `CanvasSlug.generate_securish_uuid`
    let uuid = canvas_web_core::routes::users::profile_api::securish_uuid();

    let (ar, is_new) = sdb::assign_peer_review_request(
        pool,
        reviewee_sub_id,
        reviewee_user_id,
        reviewer_sub_id,
        reviewer_user_id,
        rubric_assoc_id,
        pr_sub_id,
        &uuid,
        now,
    )
    .await?;

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);

    // `delay_if_production.create_stream_items` runs inline outside production
    if let Some(zone) = inline_zone {
        let info = canvas_db::rubric_assessments_extra::remind_submission_info(pool, reviewee_sub_id)
            .await?
            .ok_or(Fallback::AFTER_WRITE)?;
        canvas_db::rubric_assessments_extra::send_assessment_request_to_stream(
            pool, &ar, &info, is_new,
            if is_new { &[] } else { &canvas_db::rubric_assessments_extra::ASSIGN_EXISTING_LEAD },
            &zone.iana, |t| zone.utc_to_local(t), now,
        )
        .await?;
    } else if is_new {
        let stream_job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_record(
                "AssessmentRequest",
                ar.id,
                "create_stream_items",
            ),
        );
        let opts = canvas_jobs::ruby::RubyOptions {
            priority: 20,
            shard_id,
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        let mut conn = canvas_db::shards::begin_write(pool).await?;
        canvas_jobs::ruby::enqueue(&mut conn, &stream_job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        conn.commit().await?;
    }

    if course_workflow_state == "available"
        && asg.workflow_state == "published"
        && ar.workflow_state == "assigned"
    {
        let notif_name = if rubric_assoc_id.is_some() {
            "Rubric Assessment Submission Reminder"
        } else {
            "Peer Review Invitation"
        };
        if let Some(notif_id) = sdb::notification_id_by_name(pool, notif_name).await? {
            if let Some(cmeta) = sdb::course_broadcast_meta(pool, course_id).await? {
                let data = canvas_jobs::ruby::RubyValue::Hash(vec![
                    (
                        canvas_jobs::ruby::RubyValue::Symbol("course_id".into()),
                        canvas_jobs::ruby::RubyValue::Int(cmeta.id),
                    ),
                    (
                        canvas_jobs::ruby::RubyValue::Symbol("course_name".into()),
                        canvas_jobs::ruby::RubyValue::Str(cmeta.name.unwrap_or_default()),
                    ),
                ]);
                let notif_job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                    canvas_jobs::ruby::PerformableMethod::on_class(
                        "DelayedNotification",
                        "process",
                    )
                    .arg(canvas_jobs::ruby::RubyValue::ActiveRecord {
                        class: "AssessmentRequest".into(),
                        id: ar.id,
                    })
                    .arg(canvas_jobs::ruby::RubyValue::ActiveRecord {
                        class: "Notification".into(),
                        id: notif_id,
                    })
                    .arg(canvas_jobs::ruby::RubyValue::Array(vec![
                        canvas_jobs::ruby::RubyValue::Str(format!("user_{reviewer_user_id}")),
                    ]))
                    .arg(data),
                );
                let opts = canvas_jobs::ruby::RubyOptions {
                    priority: 30,
                    shard_id,
                    ..canvas_jobs::ruby::RubyOptions::default()
                };
                let mut conn = pool.acquire().await?;
                canvas_jobs::ruby::enqueue(&mut conn, &notif_job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
    }

    Ok(ar)
}

// ---------------------------------------------------------------------------
// 3. `peer_reviews_api#destroy`
// ---------------------------------------------------------------------------

async fn destroy_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_sub: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), section_param(&call, raw_section.as_deref()))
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
    let sub_id = parse_local_id(&raw_sub)?;
    let Some((_, student_id)) = sdb::submission_by_id_in_assignment(pool, asg.id, sub_id).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(raw_reviewer) = call.params.get("user_id") else {
        return Ok(call.error(ApiError::NotFound));
    };
    let reviewer_id = parse_local_id(raw_reviewer)?;

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let cw = CourseworkScope {
        assignments: vec![asg.id],
        ..CourseworkScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &cw, None).await?;
    let (can_grade, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let g = p
                .facts
                .coursework
                .assignments
                .get(&asg.id)
                .is_some_and(|pa| p.grants(pa, me, "grade"));
            let adm = p.grants(p.account(c.account), me, "read_as_admin");
            (g, adm)
        })
        .await?;

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let vis = visible_student_enrollments(
        &all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Current,
    );
    let vis_ids = unique_user_ids(&vis);
    if !vis_ids.contains(&reviewer_id) || !vis_ids.contains(&student_id) {
        return Ok(call.error(ApiError::NotFound));
    }
    if !can_grade {
        return Ok(unauthorized(&call));
    }

    // `AssessmentRequest.for_asset(@submission)` runs on the request's shard.
    let found = if canvas_core::id::GlobalId(sub_id).shard() != 0 {
        None
    } else {
        sdb::assessment_request_by_keys(pool, sub_id, reviewer_id, student_id).await?
    };
    let Some(ar) = found
    else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": { "base": "Delete failed" } }),
        )));
    };

    let rendered =
        render_assessment_requests(&call, ctx.course.id, asg.id, &[ar.clone()], &[], domain_root, now)
            .await?;
    sdb::delete_assessment_request(pool, ar.id).await?;
    if let Some(pr_sub_id) = ar.peer_review_sub_assignment_id.filter(|_| ar.workflow_state == "completed") {
        canvas_db::speedgrader_rows::update_peer_review_submission_after_destroy(
            pool,
            pr_sub_id,
            ar.assessor_id,
            now,
        )
        .await
        .map_err(Fallback::after_write)?;
    }

    Ok(call.json(rendered.into_iter().next().unwrap_or(Value::Null)))
}

// ---------------------------------------------------------------------------
// 4. `peer_reviews_api#allocate`
// ---------------------------------------------------------------------------

async fn allocate_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), section_param(&call, None)).await? {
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

    // Fast-path all validation rejections (403/400) in Rust; actual allocation creates
    // AssessmentRequests with reminders & streams, so hand the write path to Rails.
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        users: vec![viewer],
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let arows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (gs, cw) = arows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gs, &cw, None).await?;

    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let (visible, is_locked) = perm
        .ask(|p| {
            let v = view(&call, p, &arows.base);
            let av = AssignmentView {
                view: &v,
                rows: &arows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let a = &arows.assignments[&asg.id];
            let vis = av.assignment_visible_to_user(a, Some(viewer));
            let lock = av.assignment_lock_info(a)?.map(|l| (l.unlock_at, l.lock_at));
            Ok::<_, canvas_serializers::ProjectionError>((vis, lock))
        })
        .await??;
    let flag_on = perm
        .course_feature_enabled(ctx.course.id, "peer_review_allocation_and_grading")
        .await?;

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let has_student_enroll = all_enrolls
        .iter()
        .any(|e| e.user_id == viewer && e.kind == "StudentEnrollment");
    if !has_student_enroll || !visible {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": "Assignment is not assigned to you" } }),
        )));
    }
    if !flag_on {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": "Peer review allocation and grading feature is not enabled" } }),
        )));
    }
    if !asg.peer_reviews {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": "Assignment does not have peer reviews enabled" } }),
        )));
    }

    let active_student = all_enrolls.iter().any(|e| {
        e.user_id == viewer && e.kind == "StudentEnrollment" && e.workflow_state == "active"
    });
    if !active_student {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": "You cannot receive new peer review allocations because your enrollment is not active" } }),
        )));
    }

    let assessor_sub = sdb::find_assessor_submission_for_allocate(pool, asg.id, viewer).await?;
    if asg.peer_review_submission_required
        && !assessor_sub
            .as_ref()
            .is_some_and(|s| s.submission_type.is_some())
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": "You must submit the assignment before requesting peer reviews" } }),
        )));
    }

    // `low_level_locked_for?`: a module lock has neither date and passes.
    let lock_message = match is_locked {
        Some((Some(t), _)) => Some(("The assignment is locked until", t)),
        Some((None, Some(t))) => Some(("This assignment is no longer available as of", t)),
        _ => None,
    };
    let fmt_twz = |t: NaiveDateTime, chosen: Option<&str>, tz: &crate::routes::calendar::tz::CalTz| -> String {
        if tz.is_utc() {
            if chosen.is_some_and(|z| z.contains("GMT")) {
                format!("{} +0000", t.format("%Y-%m-%d %H:%M:%S"))
            } else {
                format!("{} UTC", t.format("%Y-%m-%d %H:%M:%S"))
            }
        } else {
            let off = tz.offset_at_utc(t);
            let local = t + chrono::Duration::seconds(i64::from(off));
            let (sign, a) = if off < 0 { ('-', -off) } else { ('+', off) };
            format!("{} {sign}{:02}{:02}", local.format("%Y-%m-%d %H:%M:%S"), a / 3600, (a % 3600) / 60)
        }
    };
    if let Some((prefix, t)) = lock_message {
        let (user_tz, root_tz) =
            canvas_db::gradebook_rows::user_and_root_time_zones(pool, viewer, ctx.course.root_account_id).await?;
        let chosen = user_tz.as_deref().filter(|z| !z.trim().is_empty()).or(root_tz.as_deref());
        let tz = crate::routes::calendar::tz::CalTz::for_request(user_tz.as_deref(), root_tz.as_deref())?;
        let local = tz.utc_to_local(t.representative);
        let shown = fmt_twz(t.representative, chosen, &tz).replace(&local.format("%Y").to_string(), &t.with_clock(local).iso_year());
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": format!("{prefix} {shown}") } }),
        )));
    }

    // If a PeerReviewSubAssignment exists, validate its unlock/lock dates
    if let Some(pr_sub) = sdb::peer_review_sub_assignment_dates(pool, asg.id).await? {
        let parent_a = &arows.assignments[&asg.id];
        let eff_parent_due = arows
            .overrides
            .iter()
            .filter(|o| o.assignment_id == Some(asg.id))
            .find_map(|o| o.due_at).map(crate::time_parse::WideTime::from)
            .or(parent_a.due_at);
        let pr_ovs = canvas_db::assignments_store::all_active_overrides_for_assignment(pool, pr_sub.id).await?;
        let eff_pr_unlock = pr_ovs.iter().find_map(|o| o.unlock_at).or(pr_sub.unlock_at);
        let eff_pr_lock = pr_ovs.iter().find_map(|o| o.lock_at).or(pr_sub.lock_at);
        let start_date = eff_pr_unlock.map(Into::into).or(eff_parent_due);
        if let Some(d) = start_date.filter(|&d| d > now.into()) {
            let (user_tz, root_tz) =
                canvas_db::gradebook_rows::user_and_root_time_zones(pool, viewer, ctx.course.root_account_id).await?;
            let chosen = user_tz.as_deref().filter(|z| !z.trim().is_empty()).or(root_tz.as_deref());
            let tz = crate::routes::calendar::tz::CalTz::for_request(user_tz.as_deref(), root_tz.as_deref())?;
            let local = tz.utc_to_local(d.representative);
            let shown = fmt_twz(d.representative, chosen, &tz).replace(&local.format("%Y").to_string(), &d.with_clock(local).iso_year());
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "errors": { "base": format!("Peer reviews are not available until {shown}") } }),
            )));
        }
        if let Some(d) = eff_pr_lock.filter(|&d| d < now) {
            let (user_tz, root_tz) =
                canvas_db::gradebook_rows::user_and_root_time_zones(pool, viewer, ctx.course.root_account_id).await?;
            let chosen = user_tz.as_deref().filter(|z| !z.trim().is_empty()).or(root_tz.as_deref());
            let tz = crate::routes::calendar::tz::CalTz::for_request(user_tz.as_deref(), root_tz.as_deref())?;
            let shown = fmt_twz(d, chosen, &tz);
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "errors": { "base": format!("This assignment is no longer available as of {shown}") } }),
            )));
        }
    }

    let existing = sdb::assessment_requests_for_assessor_in_assignment(pool, asg.id, viewer).await?;
    let peer_review_count = asg.peer_review_count.unwrap_or(0);
    if existing.len() as i32 >= peer_review_count {
        return Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({ "errors": { "base": "You have been assigned all required peer reviews" } }),
        )));
    }

    let Some(assessor_sub) = assessor_sub else {
        return Err(Fallback::nil_method("with_lock"));
    };

    let ongoing_reviews: Vec<sdb::AssessmentRequestRow> = existing
        .iter()
        .filter(|ar| ar.workflow_state == "assigned")
        .cloned()
        .collect();
    let total_assigned = existing.len() as i32;
    let mut remaining_needed = peer_review_count - total_assigned;

    let rules = sdb::active_allocation_rules_for_assessor(pool, asg.id, viewer).await?;
    let mut must_review: Vec<i64> = Vec::new();
    let mut should_review: BTreeSet<i64> = BTreeSet::new();
    let mut must_not_review: BTreeSet<i64> = BTreeSet::new();
    let mut should_not_review: BTreeSet<i64> = BTreeSet::new();
    for r in &rules {
        match (r.must_review, r.review_permitted) {
            (true, true) => {
                if !must_review.contains(&r.assessee_id) {
                    must_review.push(r.assessee_id);
                }
            }
            (false, true) => {
                should_review.insert(r.assessee_id);
            }
            (true, false) => {
                must_not_review.insert(r.assessee_id);
            }
            (false, false) => {
                should_not_review.insert(r.assessee_id);
            }
        }
    }

    let section_user_ids: Option<BTreeSet<i64>> = if !asg.peer_review_across_sections {
        let assessor_sections: BTreeSet<i64> = all_enrolls
            .iter()
            .filter(|e| {
                e.user_id == viewer
                    && e.kind == "StudentEnrollment"
                    && e.workflow_state == "active"
            })
            .map(|e| e.course_section_id)
            .collect();
        if assessor_sections.is_empty() {
            None
        } else {
            Some(
                all_enrolls
                    .iter()
                    .filter(|e| {
                        e.kind == "StudentEnrollment"
                            && e.workflow_state == "active"
                            && assessor_sections.contains(&e.course_section_id)
                    })
                    .map(|e| e.user_id)
                    .collect(),
            )
        }
    } else {
        None
    };

    let mut newly_allocated: Vec<sdb::AssessmentRequestRow> = Vec::new();
    let inline_zone =
        if call.ctx.app.test_mode { Some(crate::time_parse::request_zone(&call.ctx).await?) } else { None };

    // 1. Enforce `must_review` rules regardless of submission availability
    if remaining_needed > 0 && !must_review.is_empty() {
        let ongoing_user_ids: BTreeSet<i64> = ongoing_reviews.iter().map(|r| r.user_id).collect();
        let mut unassigned_must: Vec<i64> = must_review
            .iter()
            .copied()
            .filter(|uid| !ongoing_user_ids.contains(uid))
            .filter(|uid| section_user_ids.as_ref().is_none_or(|s| s.contains(uid)))
            .collect();
        unassigned_must.sort_unstable();
        for uid in unassigned_must {
            if uid == viewer {
                continue;
            }
            let target_sub_id = sdb::find_or_create_submission_minimal(
                pool,
                ctx.course.id,
                asg.id,
                uid,
                asg.root_account_id,
                now,
            )
            .await?;
            let ar = assign_peer_review_with_jobs(
                pool,
                ctx.course.id,
                &ctx.course.workflow_state,
                &asg,
                target_sub_id,
                uid,
                viewer,
                inline_zone.clone(),
                now,
            )
            .await?;
            newly_allocated.push(ar);
        }
        remaining_needed -= newly_allocated.len() as i32;
    }

    // 2. Fill remaining slots from available submissions
    if remaining_needed > 0 {
        let already_assigned: BTreeSet<i64> = existing
            .iter()
            .map(|r| r.user_id)
            .chain(newly_allocated.iter().map(|r| r.user_id))
            .collect();
        let all_subs = sdb::active_submissions_having_submission(pool, asg.id).await?;
        let mut available: Vec<sdb::AllocSubmissionRow> = all_subs
            .into_iter()
            .filter(|s| {
                s.user_id != viewer
                    && !already_assigned.contains(&s.user_id)
                    && !must_not_review.contains(&s.user_id)
                    && section_user_ids.as_ref().is_none_or(|sec| sec.contains(&s.user_id))
                    && !(asg.group_category_id.is_some()
                        && !asg.intra_group_peer_reviews
                        && assessor_sub.group_id.is_some()
                        && s.group_id == assessor_sub.group_id)
            })
            .collect();

        if total_assigned == 0 && newly_allocated.is_empty() && available.is_empty() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "base": "There are no peer reviews available to allocate to you." } }),
            )));
        }

        let avail_ids: Vec<i64> = available.iter().map(|s| s.id).collect();
        let review_counts = sdb::review_counts_for_submissions(pool, &avail_ids).await?;
        let must_set: BTreeSet<i64> = must_review.iter().copied().collect();
        let prio_of = |uid: i64| -> u8 {
            if must_set.contains(&uid) {
                1
            } else if should_review.contains(&uid) {
                2
            } else if should_not_review.contains(&uid) {
                4
            } else {
                3
            }
        };
        // Ruby `sort_by { [prio, rc, submitted_at] }` raises `ArgumentError` if two tied
        // items compare `nil <=> Time`.
        if available.len() > 1 {
            let mut by_key: HashMap<(u8, i64), (bool, bool)> = HashMap::new();
            for s in &available {
                let k = (prio_of(s.user_id), review_counts.get(&s.id).copied().unwrap_or(0));
                let entry = by_key.entry(k).or_insert((false, false));
                if s.submitted_at.is_some() { entry.0 = true; } else { entry.1 = true; }
            }
            if by_key.values().any(|&(has_some, has_none)| has_some && has_none) {
                return Err(Fallback::raised(
                    "ArgumentError",
                    "comparison of Array with Array failed".into(),
                ));
            }
        }
        available.sort_by_key(|s| {
            let prio = prio_of(s.user_id);
            let rc = review_counts.get(&s.id).copied().unwrap_or(0);
            (prio, rc, s.submitted_at)
        });

        for sub in available.into_iter().take(remaining_needed as usize) {
            let ar = assign_peer_review_with_jobs(
                pool,
                ctx.course.id,
                &ctx.course.workflow_state,
                &asg,
                sub.id,
                sub.user_id,
                viewer,
                inline_zone.clone(),
                now,
            )
            .await?;
            newly_allocated.push(ar);
        }
    }

    let mut all_requests = ongoing_reviews;
    all_requests.extend(newly_allocated);
    let includes = includes_param(&call.params);
    let rendered = render_assessment_requests(
        &call,
        ctx.course.id,
        asg.id,
        &all_requests,
        &includes,
        domain_root,
        now,
    )
    .await.map_err(Fallback::after_write)?;
    Ok(call.json(Value::Array(rendered)))
}

// ---------------------------------------------------------------------------
// Helper: batch render `assessment_requests_json`
// ---------------------------------------------------------------------------

async fn render_assessment_requests(
    call: &Call,
    course_id: i64,
    asg_id: i64,
    ars: &[sdb::AssessmentRequestRow],
    includes: &[String],
    domain_root: i64,
    now: chrono::NaiveDateTime,
) -> Result<Vec<Value>, Fallback> {
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();

    let sub_ids: Vec<i64> = ars
        .iter()
        .map(|a| a.asset_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut user_ids: Vec<i64> = ars
        .iter()
        .flat_map(|a| [a.user_id, a.assessor_id])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        submissions: sub_ids.clone(),
        users: user_ids.clone(),
        viewer,
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &need, domain_root, now).await?;

    let extras_need = SubmissionExtrasNeed {
        submissions: sub_ids,
        assignments: vec![asg_id],
        include_comments: has_str(includes, "submission_comments"),
        include_attachments: has_str(includes, "submission_comments"),
        viewer,
        ..SubmissionExtrasNeed::default()
    };
    let extras =
        SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root).await?;

    let rows = if extras.extra_user_ids.is_empty() {
        tmp_rows
    } else {
        user_ids.extend(extras.extra_user_ids.iter().copied());
        let mut need2 = need;
        need2.users = user_ids;
        AssignmentRows::load(pool, &need2, domain_root, now).await?
    };

    let (gscope, cw_scope) = rows.policy_scopes(viewer, domain_root);
    let fscope = extras.files_scope(viewer, domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;

    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;
    let out = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let a = &rows.assignments[&asg_id];
            let mut arr = Vec::with_capacity(ars.len());
            for ar in ars {
                let s = &rows.submissions[&ar.asset_id];
                arr.push(Value::Object(assessment_request_json(
                    &av, &extras, ar, s, a, includes,
                )?));
            }
            Ok::<_, canvas_serializers::ProjectionError>(arr)
        })
        .await??;

    Ok(out)
}
