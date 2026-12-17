//! `LiveAssessments::AssessmentsController` & `LiveAssessments::ResultsController`.
//! - `GET  /api/v1/courses/{course_id}/live_assessments`
//! - `POST /api/v1/courses/{course_id}/live_assessments`
//! - `GET  /api/v1/courses/{course_id}/live_assessments/{assessment_id}/results`
//! - `POST /api/v1/courses/{course_id}/live_assessments/{assessment_id}/results`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::outcomes_rubrics_rows::{self as db, LiveAssessmentResultRow, LiveAssessmentRow};
use canvas_db::outcomes_rubrics_writes::{self as writes, LiveAssessmentOutcomeResult};
use canvas_jobs::ruby::{
    PerformableMethod, RubyJob, RubyOptions, RubyValue, enqueue as enqueue_ruby_job,
    shard_id_from_default,
};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use chrono::NaiveDateTime;
use crate::time_parse::WideTime;
use serde_json::{Value, json};

use super::common::{
    Outcome, OutcomeCriterion, Perm, ScopeKind, jsonapi_meta, load_context, parse_id,
    reject, scope_for_context, unauthorized,
};
use crate::AppState;
use crate::routes::calendar::tz::CalTz;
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
                "assessed_at": r.assessed_at.utc_iso(),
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
    }

    let pool = call.ctx.app.db.default_pool();
    let mut parsed_items: Vec<(String, String, Option<(i64, Option<f64>)>)> =
        Vec::with_capacity(items.len());
    for item in items {
        let linked_outcome = if let Some(raw_oid) = item
            .get("links")
            .and_then(|l| l.get("outcome"))
            .and_then(Param::text)
            .filter(|s| !s.is_empty())
        {
            let oid = parse_id(raw_oid)?;
            let Some(o) = writes::find_course_linked_outcome(pool, course.id, oid).await? else {
                return Ok(reject(
                    &call,
                    StatusCode::BAD_REQUEST,
                    "outcome must be linked to the context",
                ));
            };
            let mastery_score = o
                .data
                .as_deref()
                .and_then(|d| canvas_core::yaml::decode(d).ok())
                .and_then(|y| {
                    let crit = y.get("rubric_criterion")?;
                    let mp = crit.get("mastery_points")?.as_f64()?;
                    let pp = crit.get("points_possible")?.as_f64()?;
                    if pp > 0.0 { Some(mp / pp) } else { None }
                });
            Some((o.id, mastery_score))
        } else {
            None
        };

        let title = item.get("title").and_then(Param::text).unwrap_or("");
        if title.trim().is_empty() {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "missing required key :title"));
        }
        let key = item.get("key").and_then(Param::text).unwrap_or("");
        if key.trim().is_empty() {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "missing required key :key"));
        }
        parsed_items.push((key.to_string(), title.to_string(), linked_outcome));
    }

    let now = call.ctx.clock.now_naive();
    let mut saved = Vec::with_capacity(parsed_items.len());
    for (key, title, linked_outcome) in parsed_items {
        let a = writes::upsert_live_assessment(pool, "Course", course.id, &key, &title, now).await?;
        if let Some((oid, mastery_score)) = linked_outcome {
            writes::align_live_assessment_outcome(
                pool,
                course.id,
                course.root_account_id,
                a.id,
                oid,
                &title,
                mastery_score,
                now,
            )
            .await?;
        }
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

/// `assessed_at:` from the param: the time-zone-aware attribute cast.
fn parse_assessed_at(zone: &CalTz, now: NaiveDateTime, p: Option<&Param>) -> Option<WideTime> {
    crate::time_parse::wide_ar_cast(zone, p.and_then(Param::text)?, now)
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
    let Some(assessment) = db::find_live_assessment(pool, "Course", course.id, assessment_id).await? else {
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
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let now = call.ctx.clock.now_naive();

    let mut grouped_order: Vec<i64> = Vec::new();
    let mut grouped: std::collections::HashMap<i64, Vec<(bool, WideTime)>> =
        std::collections::HashMap::new();
    // `group_by { |result| result[:links] and result[:links][:user] }`,
    // then each group in turn inside the transaction
    let mut by_user: Vec<(Option<&str>, Vec<&Param>)> = Vec::new();
    for item in items {
        let key = item.get("links").and_then(|l| l.get("user")).and_then(Param::text);
        match by_user.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(item),
            None => by_user.push((key, vec![item])),
        }
    }
    for (key, group) in by_user {
        let Some(uid_str) = key else {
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
        for item in group {
            let passed = item.get("passed").and_then(Param::ar_bool);
            let assessed_at = parse_assessed_at(&zone, now, item.get("assessed_at"));
            // `save!` raises `RecordInvalid`; the transaction rolls back
            // every earlier result, and nothing is written before this loop ends
            let (Some(passed), Some(assessed_at)) = (passed, assessed_at) else {
                let mut errors: Vec<crate::api::error::RecordError> = Vec::new();
                if assessed_at.is_none() {
                    errors.push(("assessed_at", "can't be blank", "blank"));
                }
                if passed.is_none() {
                    errors.push(("passed", "is not included in the list", "inclusion"));
                }
                return Ok(crate::api::error::record_invalid(&call, &errors));
            };
            if !grouped.contains_key(&uid) {
                grouped_order.push(uid);
            }
            grouped.entry(uid).or_default().push((passed, assessed_at));
        }
    }

    let assessor_id = call
        .ctx
        .login
        .as_ref()
        .map(|l| l.user.id)
        .expect("manage_assignments_edit needs a login");
    let now = call.ctx.clock.now_naive();

    let mut saved = Vec::with_capacity(items.len());
    for &uid in &grouped_order {
        if let Some(entries) = grouped.get(&uid) {
            for &(passed, assessed_at) in entries {
                let row = writes::insert_live_assessment_result(
                    pool,
                    assessment.id,
                    uid,
                    assessor_id,
                    passed,
                    assessed_at,
                )
                .await?;
                saved.push(row);
            }
        }
    }

    if !grouped_order.is_empty() {
        let alignments = writes::live_assessment_alignments(pool, assessment.id).await?;
        if !alignments.is_empty() {
            if !call.ctx.app.test_mode {
                let default_shard = canvas_db::default_shard_id(pool).await?;
                let shard_id = shard_id_from_default(default_shard);
                let users_arg = RubyValue::Array(
                    grouped_order
                        .iter()
                        .map(|&uid| RubyValue::ActiveRecord {
                            class: "User".into(),
                            id: uid,
                        })
                        .collect(),
                );
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_record(
                        "LiveAssessments::Assessment",
                        assessment.id,
                        "generate_submissions_for",
                    )
                    .arg(users_arg),
                );
                let opts = RubyOptions {
                    shard_id,
                    ..RubyOptions::default()
                };
                let mut conn = pool.acquire().await?;
                enqueue_ruby_job(&mut conn, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            } else {
                generate_submissions(pool, &assessment, course.root_account_id, &grouped_order, &alignments, now).await?;
            }
        }
    }

    Ok(call.json(serialize_results(&saved)))
}

pub async fn generate_submissions(
    pool: &canvas_db::PgPool,
    assessment: &LiveAssessmentRow,
    root_account_id: i64,
    users: &[i64],
    alignments: &[(i64, i64, Option<f64>, Option<String>)],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if alignments.is_empty() {
        return Ok(());
    }
    for &uid in users {
        let user_results =
            db::list_live_assessment_results(pool, assessment.id, Some(uid)).await?;
        if user_results.is_empty() {
            continue;
        }
        let possible = user_results.len() as f64;
        let score = user_results.iter().filter(|r| r.passed).count() as f64;
        let max_assessed = user_results
            .iter()
            .map(|r| r.assessed_at)
            .max()
            .unwrap_or_else(|| now.into());
        let sub_id = writes::upsert_live_assessment_submission(
            pool,
            assessment.id,
            uid,
            possible,
            score,
            max_assessed,
            now,
        )
        .await?;
        let (uname, uuuid) = writes::user_name_and_uuid(pool, uid)
            .await?
            .unwrap_or((None, None));
        let title = format!("{}, {}", uname.as_deref().unwrap_or(""), assessment.title);
        let percent = score / possible;
        for &(tag_id, outcome_id, mastery_score, ref lo_data) in alignments {
            let mastery = mastery_score.map(|ms| percent >= ms);
            let (mut out_possible, mut out_score) = (possible, score);
            // write-safety: an error here is ignored, never a fallback
            if let Ok(Some(crit)) = OutcomeCriterion::stored(lo_data.as_deref()) {
                if let Some(pp) = crit.points_possible {
                    out_possible = pp;
                    out_score = percent * pp;
                }
            }
            // LearningOutcomeResult#infer_defaults rescales the percentage
            // after the assessment has mapped the points to the rubric.
            // LearningOutcome#rubric_criterion supplies a five-point
            // scale with mastery at three when no criterion was persisted.
            let (pp, mp) = if lo_data.is_none() {
                (Some(5.0), Some(3.0))
            } else {
                crate::routes::speedgrader::parse_outcome_scoring(lo_data.as_deref())
            };
            let percent = crate::routes::speedgrader::calculate_outcome_percent(
                Some(out_score), Some(out_possible), mastery_score, pp, mp, None,
            ).unwrap_or(percent);
            writes::upsert_live_assessment_outcome_result(
                pool,
                &LiveAssessmentOutcomeResult {
                    content_tag_id: tag_id,
                    learning_outcome_id: outcome_id,
                    user_id: uid,
                    user_uuid: uuuid.as_deref(),
                    title: &title,
                    course_id: assessment.context_id,
                    root_account_id: root_account_id,
                    assessment_id: assessment.id,
                    submission_id: sub_id,
                    assessed_at: max_assessed,
                    score: out_score,
                    possible: out_possible,
                    percent,
                    mastery,
                    now,
                },
            )
            .await?;
        }
    }
    Ok(())
}
