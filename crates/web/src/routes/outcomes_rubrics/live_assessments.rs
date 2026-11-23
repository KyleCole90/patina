//! `LiveAssessments::AssessmentsController` & `LiveAssessments::ResultsController`.
//! - `GET  /api/v1/courses/{course_id}/live_assessments`
//! - `POST /api/v1/courses/{course_id}/live_assessments`
//! - `GET  /api/v1/courses/{course_id}/live_assessments/{assessment_id}/results`
//! - `POST /api/v1/courses/{course_id}/live_assessments/{assessment_id}/results`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::outcomes_rubrics_rows::{self as db, LiveAssessmentResultRow, LiveAssessmentRow};
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Value, json};

use super::common::{
    Outcome, Perm, ScopeKind, iso8601_utc, jsonapi_meta, load_context, parse_id, reject,
    scope_for_context, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

pub async fn assessments_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_assessments(call, course_id)).await
}

pub async fn assessments_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| create_assessments(call, course_id)).await
}

pub async fn results_index(
    State(app): State<AppState>,
    Path((course_id, assessment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        index_results(call, course_id, assessment_id)
    })
    .await
}

pub async fn results_create(
    State(app): State<AppState>,
    Path((course_id, assessment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_results(call, course_id, assessment_id)
    })
    .await
}

fn serialize_assessments(call: &Call, course_id: i64, items: &[LiveAssessmentRow]) -> Value {
    let serialized: Vec<Value> = items
        .iter()
        .map(|a| {
            json!({
                "id": a.id.to_string(),
                "key": a.key,
                "title": a.title,
            })
        })
        .collect();
    json!({
        "links": {
            "assessments.results": format!("{}/api/v1/courses/{course_id}/live_assessments/{{assessments.id}}/results", call.origin),
        },
        "assessments": serialized,
    })
}

fn serialize_results(items: &[LiveAssessmentResultRow]) -> Value {
    let serialized: Vec<Value> = items
        .iter()
        .map(|r| {
            json!({
                "id": r.id.to_string(),
                "passed": r.passed,
                "assessed_at": iso8601_utc(r.assessed_at),
                "links": {
                    "user": r.user_id.to_string(),
                    "assessor": r.assessor_id.to_string(),
                    "assessment": r.assessment_id.to_string(),
                }
            })
        })
        .collect();
    json!({ "results": serialized })
}

async fn index_assessments(call: Call, raw_course_id: String) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    // Assessment#set_policy :read => context.grants_right?(user, :view_all_grades)
    if !perm.context_grants(&ctx, me, "view_all_grades").await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let all = db::list_live_assessments(pool, "Course", course.id).await?;
    let Some(page) = Page::from_params(&call.params, all.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let base_url = format!("{}/api/v1/courses/{}/live_assessments", call.origin, course.id);
    let link = page.link_header(&base_url, &call.params);
    let meta = jsonapi_meta(&page, &base_url, &call.params);

    let mut body = serialize_assessments(&call, course.id, page.slice(&all));
    body.as_object_mut().unwrap().insert("meta".into(), meta);
    Ok(api::with_link(call.json(body), &link))
}

async fn create_assessments(call: Call, raw_course_id: String) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    // Assessment#set_policy :create => context.grants_right?(user, :manage_assignments_add)
    if !perm.context_grants(&ctx, me, "manage_assignments_add").await? {
        return Ok(unauthorized(&call));
    }

    let Some(Param::List(items)) = call.params.value("assessments") else {
        return Ok(reject(
            &call,
            StatusCode::BAD_REQUEST,
            "missing required key :assessments",
        ));
    };

    let has_outcome_links = items
        .iter()
        .any(|h| h.get("links").and_then(|l| l.get("outcome")).and_then(Param::text).is_some());
    if has_outcome_links {
        if !perm.context_grants(&ctx, me, "manage_outcomes").await? {
            return Ok(unauthorized(&call));
        }
        // Aligning outcomes calls LearningOutcome#align (content_tags + master course touch)
        return Err(Fallback("LiveAssessments::Assessment outcome align"));
    }

    for item in items {
        let title = item.get("title").and_then(Param::text).unwrap_or("");
        if title.trim().is_empty() {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "missing required key :title"));
        }
        let key = item.get("key").and_then(Param::text).unwrap_or("");
        if key.trim().is_empty() {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "missing required key :key"));
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let mut saved = Vec::with_capacity(items.len());
    for item in items {
        let title = item.get("title").and_then(Param::text).unwrap();
        let key = item.get("key").and_then(Param::text).unwrap();
        let a = writes::upsert_live_assessment(pool, "Course", course.id, key, title, now).await?;
        saved.push(a);
    }

    Ok(call.json(serialize_assessments(&call, course.id, &saved)))
}

async fn index_results(
    call: Call,
    raw_course_id: String,
    raw_assessment_id: String,
) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let assessment_id = parse_id(&raw_assessment_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_assessment) = db::find_live_assessment(pool, "Course", course.id, assessment_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    // Result#set_policy :read => assessment.grants_right?(:read) => context.grants_right?(:view_all_grades)
    if !perm.context_grants(&ctx, me, "view_all_grades").await? {
        return Ok(unauthorized(&call));
    }

    let user_filter = match call.params.get("user_id") {
        Some(raw) if !raw.is_empty() => Some(parse_id(raw)?),
        _ => None,
    };

    let all = db::list_live_assessment_results(pool, assessment_id, user_filter).await?;
    let Some(page) = Page::from_params(&call.params, all.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let base_url = format!(
        "{}/api/v1/courses/{}/live_assessments/{}/results",
        call.origin, course.id, assessment_id
    );
    let link = page.link_header(&base_url, &call.params);
    let meta = jsonapi_meta(&page, &base_url, &call.params);

    let mut body = serialize_results(page.slice(&all));
    body.as_object_mut().unwrap().insert("meta".into(), meta);
    Ok(api::with_link(call.json(body), &link))
}

async fn create_results(
    call: Call,
    raw_course_id: String,
    raw_assessment_id: String,
) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let assessment_id = parse_id(&raw_assessment_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_assessment) = db::find_live_assessment(pool, "Course", course.id, assessment_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    // Result#set_policy :create => assessment.grants_right?(:update) => context.grants_right?(:manage_assignments_edit)
    if !perm.context_grants(&ctx, me, "manage_assignments_edit").await? {
        return Ok(unauthorized(&call));
    }

    let Some(Param::List(items)) = call.params.value("results") else {
        return Ok(reject(
            &call,
            StatusCode::BAD_REQUEST,
            "missing required key :results",
        ));
    };

    for item in items {
        let Some(uid_str) = item
            .get("links")
            .and_then(|l| l.get("user"))
            .and_then(Param::text)
        else {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "missing required key :user"));
        };
        let uid = parse_id(uid_str)?;
        if !db::user_in_course(pool, course.id, uid).await? {
            return Ok(reject(
                &call,
                StatusCode::BAD_REQUEST,
                "user must be in the context",
            ));
        }
    }

    // Valid live_assessment_results creation triggers inline `generate_submissions_for`
    // which creates `live_assessments_submissions` + `learning_outcome_results` + versions.
    Err(Fallback("LiveAssessments::Assessment#generate_submissions_for"))
}
