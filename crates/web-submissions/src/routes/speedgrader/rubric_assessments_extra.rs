//! Additional `RubricAssessmentsController` routes:
//! - `create` / `update` across API, Course, Assignment `/rubric/assessments`, Account, User
//! - `destroy` across API, Course, Assignment `/rubric/assessments`, Account, User
//! - `remind` (`POST /courses/{course_id}/rubric_associations/{rubric_association_id}/remind/{assessment_request_id}`)
//! - `export` (`GET /courses/{course_id}/assignments/{assignment_id}/rubric/assessments/export`)

pub use canvas_web_core::routes::speedgrader::rubric_assessments_extra::*;
use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as YamlValue};
use canvas_db::grade_calculator::ruby_round;
use canvas_db::rubric_assessments_extra as edb;
use canvas_db::speedgrader_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::{Datelike, Timelike};
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, SgPerm, course_grants, json_f64, not_found, opt_time, parse_id_or_404, require_user,
    unauthorized, yaml_to_json,
};
use super::rubric_assessments::upsert_course_action;
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::notifications;

#[derive(Clone, Copy)]
enum CtxKind {
    Course,
    Account,
    User,
}

// ============================================================================
// Route handlers
// ============================================================================

pub async fn update_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, association_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let api_path = req.uri().path().starts_with("/api/");
    let res = api::serve_json(app, req, move |call| {
        upsert_course_action(call, course_id, Some(association_id), Some(id))
    })
    .await;
    super::rubric_assessments::api_skips_cache_buster(api_path, res)
}

pub async fn destroy_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, association_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        destroy_action(call, CtxKind::Course, course_id, Some(association_id), id)
    })
    .await
}

pub async fn assignment_create_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, _assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        upsert_course_action(call, course_id, None, None)
    })
    .await
}

pub async fn assignment_update_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, _assignment_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        upsert_course_action(call, course_id, None, Some(id))
    })
    .await
}

pub async fn assignment_destroy_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, _assignment_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        destroy_action(call, CtxKind::Course, course_id, None, id)
    })
    .await
}

pub async fn account_create_rubric_assessment(
    State(app): State<AppState>,
    Path((account_id, association_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        upsert_non_course_action(call, CtxKind::Account, account_id, association_id, None)
    })
    .await
}

pub async fn account_update_rubric_assessment(
    State(app): State<AppState>,
    Path((account_id, association_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        upsert_non_course_action(call, CtxKind::Account, account_id, association_id, Some(id))
    })
    .await
}

pub async fn account_destroy_rubric_assessment(
    State(app): State<AppState>,
    Path((account_id, association_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        destroy_action(call, CtxKind::Account, account_id, Some(association_id), id)
    })
    .await
}

pub async fn user_create_rubric_assessment(
    State(app): State<AppState>,
    Path((user_id, association_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        upsert_non_course_action(call, CtxKind::User, user_id, association_id, None)
    })
    .await
}

pub async fn user_update_rubric_assessment(
    State(app): State<AppState>,
    Path((user_id, association_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        upsert_non_course_action(call, CtxKind::User, user_id, association_id, Some(id))
    })
    .await
}

pub async fn user_destroy_rubric_assessment(
    State(app): State<AppState>,
    Path((user_id, association_id, id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        destroy_action(call, CtxKind::User, user_id, Some(association_id), id)
    })
    .await
}

pub async fn remind_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, association_id, assessment_request_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        remind_action(call, course_id, association_id, assessment_request_id)
    })
    .await
}

pub async fn export_rubric_assessments(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        export_action(call, course_id, assignment_id)
    })
    .await
}

// ============================================================================
// Context helper
// ============================================================================

enum LoadedCtx {
    Course(db::SgCourse),
    Account(edb::AccountBasic),
    User(i64),
}

impl LoadedCtx {
    fn context_pair(&self) -> (&'static str, i64) {
        match self {
            Self::Course(c) => ("Course", c.id),
            Self::Account(a) => ("Account", a.id),
            Self::User(u) => ("User", *u),
        }
    }

    fn active_only_associations(&self) -> bool {
        !matches!(self, Self::User(_))
    }
}

async fn load_ctx(call: &Call, kind: CtxKind, raw: &str, me: i64) -> Result<Option<LoadedCtx>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match kind {
        CtxKind::Course => {
            let Some(id) = parse_id_or_404(raw) else {
                return Ok(None);
            };
            Ok(db::course_by_id(pool, id).await?.map(LoadedCtx::Course))
        }
        CtxKind::Account => {
            let Some(id) = parse_id_or_404(raw) else {
                return Ok(None);
            };
            Ok(edb::account_by_id(pool, id).await?.map(LoadedCtx::Account))
        }
        CtxKind::User => {
            let uid = if raw == "self" {
                me
            } else {
                let Some(id) = parse_id_or_404(raw) else {
                    return Ok(None);
                };
                id
            };
            if edb::user_exists(pool, uid).await? {
                Ok(Some(LoadedCtx::User(uid)))
            } else {
                Ok(None)
            }
        }
    }
}

pub(super) fn ra_not_found(call: &Call) -> Outcome {
    ra_not_found_at(call, None)
}

/// `RecordNotFound` once `require_context` found `@context` (`kind`, `id`):
/// the API's JSON 404, else the 404 page in that context.
pub(super) fn ra_not_found_at(call: &Call, at: Option<(&'static str, i64)>) -> Outcome {
    if call.ctx.api {
        return Ok(not_found(call));
    }
    match at {
        Some((kind, id)) => Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(kind, id, None))),
        None => Err(Fallback::NOT_FOUND),
    }
}

/// Account/User contexts for `rubric_assessments#create` / `#update`.
/// Checks login, context, association, existing assessment & `:update` policy;
/// only falls back if Rails would proceed into `find_asset_for_assessment`.
async fn upsert_non_course_action(
    call: Call,
    kind: CtxKind,
    ctx_raw: String,
    association_raw: String,
    existing_id_raw: Option<String>,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(ctx) = load_ctx(&call, kind, &ctx_raw, me).await? else {
        return ra_not_found(&call);
    };
    let Some(assoc_id) = parse_id_or_404(&association_raw) else {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    };
    let pool = call.ctx.app.db.default_pool();
    let (ct, cid) = ctx.context_pair();
    let Some(assoc) =
        edb::find_rubric_association_in_context(pool, ct, cid, assoc_id, ctx.active_only_associations())
            .await?
    else {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    };

    let id_param = existing_id_raw
        .as_deref()
        .or_else(|| call.params.get("id"))
        .filter(|s| !s.is_empty());
    let existing_by_id = if let Some(raw) = id_param {
        if let Some(ra_id) = parse_id_or_404(raw) {
            edb::find_rubric_assessment_in_association(pool, assoc.id, ra_id).await?
        } else {
            None
        }
    } else {
        None
    };

    let has_user_id = existing_by_id.as_ref().and_then(|r| r.user_id).is_some()
        || match call.params.value("rubric_assessment") {
            Some(api::Param::Hash(h)) => match h.get("user_id") {
                Some(api::Param::Str(s) | api::Param::Num(s)) => parse_id_or_404(s).is_some(),
                _ => false,
            },
            _ => false,
        };
    if !has_user_id {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    }

    if let Some(ref ra) = existing_by_id {
        if ra.assessor_id != me && !assoc_grants_manage(&call, &assoc, me).await? {
            return Ok(unauthorized(&call));
        }
    }

    // Rails calls `@association_object.find_asset_for_assessment`, which only exists on `AbstractAssignment`.
    Err(Fallback::raised(
        "NoMethodError",
        "undefined method 'find_asset_for_assessment' for association object".into(),
    ))
}

// ============================================================================
// DELETE destroy
// ============================================================================

async fn assoc_grants_manage(
    call: &Call,
    assoc: &db::SgRubricAssociation,
    me: i64,
) -> Result<bool, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match assoc.context_type.as_str() {
        "Course" => {
            let Some(course) = db::course_by_id(pool, assoc.context_id).await? else {
                return Ok(false);
            };
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
                courses: vec![CourseId(course.id)],
                ..Default::default()
            };
            let mut perm = SgPerm::load(call, &scope).await?;
            perm.ask(|p| course_grants(p, course.id, me, "manage_rubrics"))
                .await
        }
        "Account" => {
            let Some(acct) = edb::account_by_id(pool, assoc.context_id).await? else {
                return Ok(false);
            };
            let mut accounts = vec![AccountId(acct.id)];
            if let Some(root_id) = acct.root_account_id {
                if root_id != acct.id {
                    accounts.push(AccountId(root_id));
                }
            }
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts,
                ..Default::default()
            };
            let mut perm = SgPerm::load(call, &scope).await?;
            perm.ask(|p| {
                p.facts
                    .accounts
                    .get(&AccountId(acct.id))
                    .is_some_and(|a| p.grants(a, Some(UserId(me)), "manage_rubrics"))
            })
            .await
        }
        // `User` policy does not grant `:manage_rubrics`
        _ => Ok(false),
    }
}

async fn destroy_action(
    call: Call,
    kind: CtxKind,
    ctx_raw: String,
    association_raw: Option<String>,
    id_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(ctx) = load_ctx(&call, kind, &ctx_raw, me).await? else {
        return ra_not_found(&call);
    };
    let assoc_str = match association_raw
        .as_deref()
        .or_else(|| call.params.get("rubric_association_id"))
    {
        Some(s) if !s.is_empty() => s,
        _ => return ra_not_found_at(&call, Some(ctx.context_pair())),
    };
    let Some(assoc_id) = parse_id_or_404(assoc_str) else {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    };
    let pool = call.ctx.app.db.default_pool();
    let (ct, cid) = ctx.context_pair();
    let Some(assoc) =
        edb::find_rubric_association_in_context(pool, ct, cid, assoc_id, ctx.active_only_associations())
            .await?
    else {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    };
    let Some(rubric) = db::find_rubric(pool, assoc.rubric_id).await? else {
        return Err(Fallback::nil_method("rubric_assessments"));
    };
    let Some(assessment_id) = parse_id_or_404(&id_raw) else {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    };
    let Some(ra) = edb::find_rubric_assessment_in_rubric(pool, rubric.id, assessment_id).await? else {
        return ra_not_found_at(&call, Some(ctx.context_pair()));
    };

    // `authorized_action(@assessment, @current_user, :delete)`:
    // `rubric_association&.grants_right?(user, session, :manage)`
    let can_delete = match ra.rubric_association_id {
        Some(ra_assoc_id) if ra_assoc_id == assoc.id => assoc_grants_manage(&call, &assoc, me).await?,
        Some(ra_assoc_id) => match edb::find_rubric_association_by_id(pool, ra_assoc_id).await? {
            Some(other) => assoc_grants_manage(&call, &other, me).await?,
            None => false,
        },
        None => false,
    };
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    // Pre-write checks before any DB mutation
    let linked_ars = edb::linked_assessment_requests_for_destroy(pool, ra.id).await?;
    let pr_updates: Vec<(i64, i64)> = linked_ars
        .iter()
        .filter_map(|ar| {
            if ar.workflow_state == "completed" {
                ar.peer_review_sub_assignment_id.map(|pr_id| (pr_id, ar.assessor_id))
            } else {
                None
            }
        })
        .collect();

    let active_lor_ids = edb::active_outcome_result_ids_for_assessment(pool, ra.id).await?;
    let rollup_enabled = if !active_lor_ids.is_empty() {
        let perm = SgPerm::load(&call, &GroupScope::default()).await?;
        perm.site_admin_flag("outcomes_rollup_propagation").await?
    } else {
        false
    };

    let ar_ids: Vec<i64> = linked_ars.iter().map(|ar| ar.id).collect();
    let now = call.ctx.clock.now_naive();
    edb::destroy_rubric_assessment(pool, &ra, &ar_ids, &active_lor_ids, now).await?;

    for (pr_sub_id, assessor_id) in pr_updates {
        db::update_peer_review_submission_after_destroy(pool, pr_sub_id, assessor_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if rollup_enabled && ct == "Course" {
        if let Some(student_id) = ra.user_id {
            crate::routes::outcomes_rubrics::callbacks::enqueue_student_rollups(pool, cid, &[student_id], now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    Ok(call.json(json!({ "rubric_assessment": rubric_assessment_full_json(&ra) })))
}

fn rubric_assessment_full_json(ra: &edb::RubricAssessmentFull) -> Value {
    let data_json = ra
        .data
        .as_deref()
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or(Value::Null);
    let score = ra.score.map(|s| ruby_round(s, 4));
    let mut obj = Map::new();
    obj.insert("id".into(), json!(ra.id));
    obj.insert("user_id".into(), json!(ra.user_id));
    obj.insert("rubric_id".into(), json!(ra.rubric_id));
    obj.insert("rubric_association_id".into(), json!(ra.rubric_association_id));
    obj.insert("score".into(), score.map_or(Value::Null, json_f64));
    obj.insert("data".into(), data_json);
    obj.insert("created_at".into(), opt_time(ra.created_at));
    obj.insert("updated_at".into(), opt_time(ra.updated_at));
    obj.insert("artifact_id".into(), json!(ra.artifact_id));
    obj.insert("artifact_type".into(), json!(ra.artifact_type));
    obj.insert("assessment_type".into(), json!(ra.assessment_type));
    obj.insert("assessor_id".into(), json!(ra.assessor_id));
    obj.insert("artifact_attempt".into(), json!(ra.artifact_attempt));
    obj.insert("hide_points".into(), json!(ra.hide_points));
    obj.insert("root_account_id".into(), json!(ra.root_account_id.map(|v| canvas_core::id::GlobalId(v).stored_on(ra.id))));
    obj.insert(
        "rubric_assessment_imports_id".into(),
        json!(ra.rubric_assessment_imports_id),
    );
    Value::Object(obj)
}

// ============================================================================
// POST remind
// ============================================================================

async fn remind_action(
    call: Call,
    course_raw: String,
    association_raw: String,
    req_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(cid) = parse_id_or_404(&course_raw) else {
        return ra_not_found(&call);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return ra_not_found(&call);
    };
    let at = Some(("Course", course.id));
    let Some(assoc_id) = parse_id_or_404(&association_raw) else {
        return ra_not_found_at(&call, at);
    };
    let Some(req_id) = parse_id_or_404(&req_raw) else {
        return ra_not_found_at(&call, at);
    };
    let Some(assoc) = db::find_rubric_association_in_course(pool, course.id, assoc_id).await?
    else {
        return ra_not_found_at(&call, at);
    };
    let Some(ar) = edb::find_assessment_request_in_association(pool, assoc.id, req_id).await? else {
        return ra_not_found_at(&call, at);
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    if !perm.ask(|p| course_grants(p, course.id, me, "manage_rubrics")).await? {
        return Ok(unauthorized(&call));
    }

    let sub_info = if ar.asset_type == "Submission" {
        edb::remind_submission_info(pool, ar.asset_id).await?
    } else {
        None
    };

    let should_send = ar.workflow_state == "assigned"
        && match &sub_info {
            Some(info) => {
                info.course_workflow_state == "available"
                    && info.assignment_workflow_state == "published"
            }
            None => false,
        };

    // Plan notification BEFORE any write
    let planned_notif = if should_send {
        let info = sub_info.as_ref().unwrap();
        let notif_name = if assoc.workflow_state == "active" {
            "Rubric Assessment Submission Reminder"
        } else {
            "Peer Review Invitation"
        };
        notifications::plan_context(pool, notif_name, &[ar.assessor_id], info.course_root_account_id, &[info.course_id])
            .await?
    } else {
        None
    };

    let now = call.ctx.clock.now_naive();
    let generated_uuid = securish_uuid();
    let updated = edb::update_assessment_request_reminder(pool, ar.id, &generated_uuid, now).await?;

    if updated.workflow_state == "completed" {
        edb::delete_completed_ar_ignores(pool, updated.id, updated.assessor_id).await?;
    }

    // `on_update_send_to_streams { assessor }`
    let user_rows = db::users_by_ids(pool, &[updated.user_id]).await?;
    let user_short_name = user_rows.first().and_then(|u| u.short_name.as_deref());
    let stream_course_id = sub_info.as_ref().map(|i| i.course_id);
    let context_short_name = sub_info
        .as_ref()
        .and_then(|i| i.course_short_name.as_deref())
        .unwrap_or("");
    let stream_yaml = assessment_request_stream_yaml(
        &updated,
        stream_course_id.map(|_| context_short_name),
        user_short_name,
    );
    edb::upsert_assessment_request_stream_item(
        pool,
        updated.id,
        stream_course_id,
        updated.assessor_id,
        &stream_yaml,
        now,
    )
    .await?;

    if let (Some((notif, plan)), Some(info)) = (planned_notif, sub_info.as_ref()) {
        let rendered = if assoc.workflow_state == "active" {
            notifications::rubric_assessment_submission_reminder(
                &call.origin,
                info.course_id,
                info.course_name.as_deref().unwrap_or(""),
                info.assignment_id,
                info.assignment_title.as_deref().unwrap_or(""),
                info.user_id,
                info.anonymous_peer_reviews.unwrap_or(false),
                info.anonymous_id.as_deref(),
            )
        } else {
            let reviewee_name = user_rows
                .first()
                .and_then(|u| u.name.as_deref())
                .unwrap_or("");
            notifications::peer_review_invitation(
                &call.origin,
                info.course_id,
                info.course_name.as_deref().unwrap_or(""),
                info.assignment_id,
                info.user_id,
                reviewee_name,
                info.anonymous_peer_reviews.unwrap_or(false),
                info.anonymous_id.as_deref(),
            )
        };
        let msgs: Vec<_> = plan.deliveries.iter().map(|_| rendered.clone()).collect();
        notifications::write_notice_in_zone(
            pool, &notif, &plan, ("Course", info.course_id), ("AssessmentRequest", ar.id),
            Some(info.course_root_account_id), &msgs, now, ("Etc/UTC", now), |_| {
                if assoc.workflow_state == "active" {
                    let title = info.assignment_title.as_deref().unwrap_or("");
                    let course = info.course_name.as_deref().unwrap_or("");
                    (rendered.subject.clone(), rendered.url.clone(), format!("\nYou've been reminded to assess: {title}, {course}:\n"))
                } else {
                    let link = format!("{}/courses/{}/assignments/{}/submissions/{}", call.origin, info.course_id, info.assignment_id, info.user_id);
                    let reviewee = if info.anonymous_peer_reviews.unwrap_or(false) {
                        "Anonymous User"
                    } else {
                        user_rows.first().and_then(|u| u.name.as_deref()).unwrap_or_default()
                    };
                    (rendered.subject.clone(), Some(link.clone()), format!("\nYou've been invited to peer review {reviewee}. Follow this link to review them: {link}.\n"))
                }
            },
        ).await.map_err(Fallback::after_write)?;
    }

    Ok(call.json(json!({ "assessment_request": assessment_request_json(&updated) })))
}

fn assessment_request_json(ar: &edb::AssessmentRequestFull) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(ar.id));
    obj.insert("rubric_assessment_id".into(), json!(ar.rubric_assessment_id));
    obj.insert("user_id".into(), json!(ar.user_id));
    obj.insert("asset_id".into(), json!(ar.asset_id));
    obj.insert("asset_type".into(), json!(ar.asset_type));
    obj.insert("assessor_asset_id".into(), json!(ar.assessor_asset_id));
    obj.insert("assessor_asset_type".into(), json!(ar.assessor_asset_type));
    obj.insert("workflow_state".into(), json!(ar.workflow_state));
    obj.insert("created_at".into(), opt_time(Some(ar.created_at)));
    obj.insert("updated_at".into(), opt_time(Some(ar.updated_at)));
    obj.insert("rubric_association_id".into(), json!(ar.rubric_association_id));
    obj.insert("assessor_id".into(), json!(ar.assessor_id));
    obj.insert(
        "peer_review_sub_assignment_id".into(),
        json!(ar.peer_review_sub_assignment_id),
    );
    Value::Object(obj)
}

fn securish_uuid() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 40];
    let _ = getrandom::fill(&mut bytes);
    bytes
        .iter()
        .map(|b| CHARS[(*b as usize) % CHARS.len()] as char)
        .collect()
}

fn assessment_request_stream_yaml(
    ar: &edb::AssessmentRequestFull,
    context_short_name: Option<&str>,
    user_short_name: Option<&str>,
) -> String {
    use canvas_core::yaml::Value as Y;
    let ytime = |t: chrono::NaiveDateTime| {
        Y::Time(yaml::Time {
            year: t.year(),
            month: t.month() as u8,
            day: t.day() as u8,
            hour: t.hour() as u8,
            min: t.minute() as u8,
            sec: t.second() as u8,
            nsec: t.nanosecond(),
            utc: true,
            utc_offset: 0,
        })
    };
    let ystr = |s: Option<&str>| s.map_or(Y::Nil, |v| Y::Str(v.to_string()));
    let yint = |n: Option<i64>| n.map_or(Y::Nil, Y::Int);
    let mut entries = vec![
        (Y::Str("id".into()), Y::Int(ar.id)),
        (Y::Str("rubric_assessment_id".into()), yint(ar.rubric_assessment_id)),
        (Y::Str("user_id".into()), Y::Int(ar.user_id)),
        (Y::Str("asset_id".into()), Y::Int(ar.asset_id)),
        (Y::Str("asset_type".into()), Y::Str(ar.asset_type.clone())),
        (Y::Str("assessor_asset_id".into()), Y::Int(ar.assessor_asset_id)),
        (
            Y::Str("assessor_asset_type".into()),
            Y::Str(ar.assessor_asset_type.clone()),
        ),
        (Y::Str("workflow_state".into()), Y::Str(ar.workflow_state.clone())),
        (Y::Str("created_at".into()), ytime(ar.created_at)),
        (Y::Str("updated_at".into()), ytime(ar.updated_at)),
        (Y::Str("uuid".into()), ystr(ar.uuid.as_deref())),
        (Y::Str("rubric_association_id".into()), yint(ar.rubric_association_id)),
        (Y::Str("assessor_id".into()), Y::Int(ar.assessor_id)),
        (
            Y::Str("peer_review_sub_assignment_id".into()),
            yint(ar.peer_review_sub_assignment_id),
        ),
    ];
    if let Some(csn) = context_short_name {
        entries.push((Y::Str("context_short_name".into()), Y::Str(csn.to_string())));
    }
    entries.push((Y::Str("type".into()), Y::Str("AssessmentRequest".into())));
    entries.push((Y::Str("user_short_name".into()), ystr(user_short_name)));
    yaml::encode(&Y::Hash(entries))
}

// ============================================================================
// GET export
// ============================================================================

async fn export_action(call: Call, course_raw: String, assignment_raw: String) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(cid) = parse_id_or_404(&course_raw) else {
        return ra_not_found(&call);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return ra_not_found(&call);
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            course_grants(p, course.id, me, "manage_grades")
                || course_grants(p, course.id, me, "view_all_grades")
        })
        .await?;
    if !allowed {
        if call.ctx.api {
            return Ok(unauthorized(&call));
        }
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, None)));
    }

    let at = Some(("Course", course.id));
    let Some(asg_id) = parse_id_or_404(&assignment_raw) else {
        return ra_not_found_at(&call, at);
    };
    let Some(asg) = edb::export_assignment_by_id(pool, asg_id).await? else {
        return ra_not_found_at(&call, at);
    };

    let Some(assoc) = edb::assignment_grading_rubric_association(pool, asg.id).await? else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Assignment not found or does not have a rubric association" }),
        ));
    };

    let is_anon = if !asg.anonymous_grading {
        false
    } else if asg.moderated_grading {
        asg.grades_published_at.is_none()
    } else {
        db::unposted_anonymous_submissions_exists(pool, asg.id, asg.context_id).await?
    };
    if is_anon {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Rubric export is not supported for assignments with anonymous grading" }),
        ));
    }

    let Some(rubric) = db::find_rubric(pool, assoc.rubric_id).await? else {
        return Err(Fallback::nil_method("criteria_object"));
    };

    let criteria = parse_export_criteria(rubric.data.as_deref())?;
    let rubric_criteria_count = edb::rubric_criteria_count(pool, rubric.id).await? as usize;
    let rating_visible = !rubric.free_form_criterion_comments.unwrap_or(false);
    let points_visible = !assoc.hide_points.unwrap_or(false);

    let filter = call
        .params
        .get("filter")
        .filter(|s| !s.is_empty())
        .unwrap_or("all");
    let add_completed = filter == "completed" || filter == "all";
    let add_non_completed = filter == "non-completed" || filter == "all";

    let students = edb::export_students(pool, asg.id, asg.context_id).await?;
    let student_ids: Vec<i64> = students.iter().map(|s| s.id).collect();
    let raw_assessments = edb::export_assessments(pool, assoc.id, &student_ids).await?;
    let mut assessments_by_user: HashMap<i64, Option<String>> = HashMap::new();
    for ra in raw_assessments {
        if let Some(uid) = ra.user_id {
            assessments_by_user.insert(uid, ra.data);
        }
    }

    let mut csv = String::new();
    let mut header_row: Vec<String> = vec!["Student Id".into(), "Student Name".into()];
    for c in &criteria {
        if rating_visible {
            header_row.push(format!("{} - Rating", c.description));
        }
        if points_visible {
            header_row.push(format!("{} - Points", c.description));
        }
        header_row.push(format!("{} - Comments", c.description));
    }
    push_csv_row(&mut csv, &header_row);

    for student in &students {
        if let Some(data_opt) = assessments_by_user.get(&student.id) {
            if !add_completed {
                continue;
            }
            let ratings = parse_export_assessment_ratings(data_opt.as_deref());
            let mut row = Vec::new();
            row.push(student.id.to_string());
            row.push(student.sortable_name.clone().unwrap_or_default());
            for c in &criteria {
                let r = ratings.get(&c.id);
                if rating_visible {
                    row.push(r.and_then(|x| x.description.clone()).unwrap_or_default());
                }
                if points_visible {
                    row.push(r.and_then(|x| x.points.clone()).unwrap_or_default());
                }
                row.push(r.and_then(|x| x.comments.clone()).unwrap_or_default());
            }
            push_csv_row(&mut csv, &row);
        } else if add_non_completed {
            let mut row = Vec::new();
            row.push(student.id.to_string());
            row.push(student.sortable_name.clone().unwrap_or_default());
            for _ in 0..rubric_criteria_count {
                if rating_visible {
                    row.push(String::new());
                }
                if points_visible {
                    row.push(String::new());
                }
                row.push(String::new());
            }
            push_csv_row(&mut csv, &row);
        }
    }

    let mut res = (StatusCode::OK, csv).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv"));
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static(
            "attachment; filename=\"export_rubric_assessments.csv\"; filename*=UTF-8''export_rubric_assessments.csv",
        ),
    );
    h.insert(
        header::HeaderName::from_static("content-transfer-encoding"),
        HeaderValue::from_static("binary"),
    );
    Ok(res)
}

struct ExportCriterion {
    id: String,
    description: String,
}

fn parse_export_criteria(raw: Option<&str>) -> Result<Vec<ExportCriterion>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let parsed = crate::api::raised::yaml(s)?;
    let val = yaml_to_json(&parsed);
    let arr = match val {
        Value::Array(arr) => arr,
        Value::Null | Value::Bool(false) => return Ok(vec![]),
        _ => {
            return Err(Fallback::raised(
                "ActiveRecord::SerializationTypeMismatch",
                "Attribute was supposed to be a Array".into(),
            ));
        }
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(m) = item.as_object() else { continue };
        let id = m
            .get("id")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .unwrap_or_default();
        let description = m
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(ExportCriterion { id, description });
    }
    Ok(out)
}

struct ExportRating {
    description: Option<String>,
    points: Option<String>,
    comments: Option<String>,
}

fn ruby_val_str(v: &YamlValue) -> Option<String> {
    match v {
        YamlValue::Nil => None,
        YamlValue::Str(s) => Some(s.clone()),
        YamlValue::Int(n) => Some(n.to_string()),
        YamlValue::Float(f) => {
            if f.fract() == 0.0 && f.is_finite() {
                Some(format!("{f:.1}"))
            } else {
                Some(f.to_string())
            }
        }
        YamlValue::Bool(b) => Some(b.to_string()),
        YamlValue::Symbol(s) => Some(s.clone()),
        _ => None,
    }
}

fn parse_export_assessment_ratings(raw: Option<&str>) -> HashMap<String, ExportRating> {
    let mut map = HashMap::new();
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return map;
    };
    let Ok(YamlValue::Array(items)) = yaml::decode(s) else {
        return map;
    };
    for item in items {
        let YamlValue::Hash(pairs) = item else { continue };
        let mut cid = None;
        let mut desc = None;
        let mut pts = None;
        let mut comments = None;
        for (k, v) in pairs {
            let key = match k {
                YamlValue::Symbol(s) | YamlValue::Str(s) => s,
                _ => continue,
            };
            match key.as_str() {
                "criterion_id" => cid = ruby_val_str(&v),
                "description" => desc = ruby_val_str(&v),
                "points" => pts = ruby_val_str(&v),
                "comments" => comments = ruby_val_str(&v),
                _ => {}
            }
        }
        if let Some(id) = cid {
            map.insert(
                id,
                ExportRating {
                    description: desc,
                    points: pts,
                    comments,
                },
            );
        }
    }
    map
}

fn push_csv_row(out: &mut String, fields: &[String]) {
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if f.contains([',', '"', '\n', '\r']) {
            out.push('"');
            for ch in f.chars() {
                if ch == '"' {
                    out.push('"');
                }
                out.push(ch);
            }
            out.push('"');
        } else {
            out.push_str(f);
        }
    }
    out.push('\n');
}
