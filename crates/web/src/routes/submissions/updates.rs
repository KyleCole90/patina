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
        create_submission_action(call, Some(course_id), None, assignment_id, true, true, lang)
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
        create_submission_action(call, None, Some(section_id), assignment_id, true, true, lang)
    })
    .await
}

pub(super) async fn web_create_action_pub(
    call: Call,
    course_id: String,
    assignment_id: String,
    wants_json: bool,
    lang: Option<String>,
) -> Outcome {
    create_submission_action(call, Some(course_id), None, assignment_id, false, wants_json, lang).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn web_update_action_pub(
    call: Call,
    course_id: String,
    assignment_id: String,
    user_id: String,
    lang: Option<String>,
    json: bool,
    upload: Option<crate::file_store::UploadedFile>,
    text: bool,
) -> Outcome {
    web_update_action(call, course_id, assignment_id, user_id, lang, json, upload, text).await
}

pub(super) async fn web_create(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = accepts_json(&req) || req.uri().path().ends_with(".json");
    api::serve_json(app, req, move |call| {
        create_submission_action(call, Some(course_id), None, assignment_id, false, wants_json, lang)
    })
    .await
}

pub(super) async fn web_update(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let json = accepts_json(&req) || req.uri().path().ends_with(".json");
    let user_id = user_id.strip_suffix(".json").unwrap_or(&user_id).to_string();
    // SpeedGrader's comment with a file posts to `:id.text` (`ajaxJSONFiles`)
    let (user_id, text) = split_text_format(user_id);
    api::serve_json_upload_matching(app, req, is_comment_file_field, move |call, upload| {
        web_update_action(call, course_id, assignment_id, user_id, lang, json, upload, text)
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
    let (user_id, text) = split_text_format(user_id);
    api::serve_json_upload_matching(app, req, is_comment_file_field, move |call, upload| async move {
        super::require_put_override(&call)?;
        web_update_action(call, course_id, assignment_id, user_id, lang, json, upload, text).await
    })
    .await
}

/// A comment file SpeedGrader uploads: `attachments[n][uploaded_data]`, `n`
/// counting from 1 per page (Rails reads every index).
fn is_comment_file_field(name: &str) -> bool {
    name.strip_prefix("attachments[")
        .and_then(|r| r.strip_suffix("][uploaded_data]"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `:id.text` (the router's `format: "text"`) and the bare id.
fn split_text_format(raw: String) -> (String, bool) {
    match raw.strip_suffix(".text") {
        Some(id) => (id.to_string(), true),
        None => (raw, false),
    }
}

fn accepts_json(req: &Request) -> bool {
    crate::routes::modules::wants_json(
        crate::api::format::negotiated_accept(req.headers()),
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
        GradeError::NilMethod(method) => {
            crate::after_write::note_team("quizzes");
            Err(Fallback::nil_method(method))
        }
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

fn parse_i64_list_param(p: Option<&Param>) -> Vec<i64> {
    match p {
        Some(Param::List(items)) => items
            .iter()
            .filter_map(|v| parse_i64_param(Some(v)))
            .collect(),
        Some(Param::Hash(map)) => {
            let mut pairs: Vec<(usize, i64)> = map
                .iter()
                .filter_map(|(k, v)| Some((k.parse::<usize>().ok()?, parse_i64_param(Some(v))?)))
                .collect();
            pairs.sort_by_key(|(k, _)| *k);
            pairs.into_iter().map(|(_, v)| v).collect()
        }
        Some(Param::Str(s) | Param::Num(s)) => s
            .split(',')
            .filter_map(|part| part.trim().parse::<i64>().ok())
            .collect(),
        _ => vec![],
    }
}

/// The non-empty `attachments[*][uploaded_data]` strings; `None` for any other shape.
fn uploaded_data_names(p: Option<&Param>) -> Option<Vec<String>> {
    let Some(Param::Hash(map)) = p else {
        return None;
    };
    let mut names = Vec::new();
    for entry in map.values() {
        let Param::Hash(inner) = entry else {
            return None;
        };
        match inner.get("uploaded_data") {
            Some(Param::Str(s)) if !s.is_empty() => names.push(s.clone()),
            Some(Param::Str(_)) => {}
            _ => return None,
        }
    }
    Some(names)
}

fn has_non_empty_uploaded_attachments(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) => false,
        Some(Param::Hash(map)) => map.values().any(|entry| match entry {
            Param::Hash(inner) => inner
                .get("uploaded_data")
                .and_then(Param::text)
                .is_some_and(|s| !s.trim().is_empty()),
            Param::Str(s) | Param::Num(s) => !s.trim().is_empty(),
            _ => true,
        }),
        Some(Param::List(items)) => !items.is_empty(),
        Some(Param::Str(s) | Param::Num(s)) => !s.trim().is_empty(),
        Some(Param::Bool(b)) => *b,
    }
}

struct ApiRubricRating {
    id: String,
    points: f64,
    description: String,
}

struct ApiRubricCriterion {
    id: String,
    points: f64,
    learning_outcome_id: Option<i64>,
    ignore_for_scoring: bool,
    mastery_points: Option<f64>,
    criterion_use_range: bool,
    ratings: Vec<ApiRubricRating>,
}

fn parse_api_rubric_criteria(raw: Option<&str>) -> Result<Vec<ApiRubricCriterion>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let parsed = crate::api::raised::yaml(s)?;
    let val = crate::routes::speedgrader::common::yaml_to_json(&parsed);
    let Some(arr) = val.as_array() else {
        return Ok(vec![]);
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
        let points = m.get("points").and_then(Value::as_f64).unwrap_or(0.0);
        let learning_outcome_id = m.get("learning_outcome_id").and_then(Value::as_i64);
        let ignore_for_scoring = m
            .get("ignore_for_scoring")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mastery_points = m.get("mastery_points").and_then(Value::as_f64);
        let criterion_use_range = m
            .get("criterion_use_range")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut ratings = Vec::new();
        if let Some(rarr) = m.get("ratings").and_then(Value::as_array) {
            for r in rarr {
                if let Some(rm) = r.as_object() {
                    let rid = rm
                        .get("id")
                        .and_then(|v| {
                            v.as_str()
                                .map(str::to_string)
                                .or_else(|| v.as_i64().map(|n| n.to_string()))
                        })
                        .unwrap_or_default();
                    let rpts = rm.get("points").and_then(Value::as_f64).unwrap_or(0.0);
                    let rdesc = rm
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ratings.push(ApiRubricRating {
                        id: rid,
                        points: rpts,
                        description: rdesc,
                    });
                }
            }
        }
        out.push(ApiRubricCriterion {
            id,
            points,
            learning_outcome_id,
            ignore_for_scoring,
            mastery_points,
            criterion_use_range,
            ratings,
        });
    }
    Ok(out)
}

fn escape_html_comment(s: &str) -> String {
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

fn build_api_rubric_ratings(
    criteria: &[ApiRubricCriterion],
    ra_params: &indexmap::IndexMap<String, Param>,
    outcome_extra_credit: bool,
) -> (Vec<canvas_core::yaml::RubyValue>, Option<f64>, bool, bool, bool) {
    use canvas_core::yaml::RubyValue;
    let mut ratings_ruby = Vec::new();
    let mut total_score: Option<f64> = None;
    let mut replace_ratings = false;
    let mut wants_save_comment = false;
    let mut any_comments_or_points = false;

    for crit in criteria {
        let Some(Param::Hash(data)) = ra_params.get(&crit.id) else {
            continue;
        };
        replace_ratings = true;
        if data.get("save_comment").and_then(Param::text) == Some("1") {
            wants_save_comment = true;
        }
        let points_str = data
            .get("points")
            .and_then(Param::text)
            .filter(|s| !s.trim().is_empty());
        let has_score = points_str.is_some();
        let points = points_str.map(|s| {
            let raw = s.trim().parse::<f64>().unwrap_or(0.0);
            if crit.learning_outcome_id.is_some() && !outcome_extra_credit {
                raw.min(crit.points)
            } else {
                raw
            }
        });
        if !crit.ignore_for_scoring {
            if let Some(pts) = points {
                *total_score.get_or_insert(0.0) += pts;
            }
        }
        let mut rating_id = data
            .get("rating_id")
            .and_then(Param::text)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut description = data
            .get("description")
            .and_then(Param::text)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let comments = match data.get("comments") {
            Some(Param::Str(s)) => Some(s.clone()),
            _ => None,
        };
        if has_score || comments.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            any_comments_or_points = true;
        }
        let pts_f = points.unwrap_or(0.0);
        for (idx, r) in crit.ratings.iter().enumerate() {
            let next_pts = crit.ratings.get(idx + 1).map(|nr| nr.points).unwrap_or(0.0);
            let exact = (r.points - pts_f).abs() < f64::EPSILON;
            let in_range = crit.criterion_use_range && r.points > pts_f && next_pts < pts_f;
            if exact || in_range {
                if description.is_none() {
                    description = Some(r.description.clone());
                }
                if rating_id.is_none() {
                    rating_id = Some(r.id.clone());
                }
            }
        }
        let final_desc = description
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "No details".to_string());
        let comments_html = comments
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(escape_html_comment);

        let mut rhash: Vec<(RubyValue, RubyValue)> = vec![(
            RubyValue::Symbol("id".into()),
            rating_id
                .as_deref()
                .map_or(RubyValue::Nil, |s| RubyValue::Str(s.into())),
        )];
        if has_score {
            rhash.push((
                RubyValue::Symbol("points".into()),
                RubyValue::Float(points.unwrap_or(0.0)),
            ));
        }
        rhash.push((
            RubyValue::Symbol("criterion_id".into()),
            RubyValue::Str(crit.id.clone()),
        ));
        rhash.push((
            RubyValue::Symbol("learning_outcome_id".into()),
            crit.learning_outcome_id
                .map_or(RubyValue::Nil, RubyValue::Int),
        ));
        if crit.ignore_for_scoring {
            rhash.push((
                RubyValue::Symbol("ignore_for_scoring".into()),
                RubyValue::Bool(true),
            ));
        }
        rhash.push((
            RubyValue::Symbol("description".into()),
            RubyValue::Str(final_desc),
        ));
        rhash.push((
            RubyValue::Symbol("comments_enabled".into()),
            RubyValue::Bool(true),
        ));
        rhash.push((
            RubyValue::Symbol("comments".into()),
            comments
                .as_deref()
                .map_or(RubyValue::Nil, |s| RubyValue::Str(s.into())),
        ));
        if let (Some(mp), Some(pts)) = (crit.mastery_points, points) {
            rhash.push((
                RubyValue::Symbol("above_threshold".into()),
                RubyValue::Bool(pts > mp),
            ));
        }
        if let Some(html) = comments_html {
            rhash.push((
                RubyValue::Symbol("comments_html".into()),
                RubyValue::Str(html),
            ));
        }
        ratings_ruby.push(RubyValue::Hash(rhash));
    }
    (
        ratings_ruby,
        total_score,
        replace_ratings,
        wants_save_comment,
        any_comments_or_points,
    )
}

#[allow(clippy::too_many_arguments)]
/// SubmissionComment#on_create_send_to_streams sends a student's comment
/// to Course#instructors_in_charge_of, and anyone else's to the student.
async fn comment_instructors(call: &Call, course: i64, student: i64) -> Result<Vec<i64>, Fallback> {
    let ids =
        canvas_db::graphql_wave6::instructor_candidates_for_student(call.ctx.app.db.default_pool(), course, student)
            .await?;
    if ids.is_empty() {
        return Ok(ids);
    }
    let scope = GroupScope {
        users: ids.iter().copied().map(UserId).collect(),
        courses: vec![CourseId(course)],
        ..Default::default()
    };
    let mut perm = SubPerm::load(call, &scope, &Default::default(), None).await?;
    perm.ask(|p| {
        let course = &p.facts.courses[&CourseId(course)];
        ids.iter()
            .copied()
            .filter(|id| {
                let user = Some(UserId(*id));
                p.grants(course, user, "view_all_grades") || p.grants(course, user, "manage_grades")
            })
            .collect()
    })
    .await
}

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

    let asg_id = parse_local_id(&raw_asg)?;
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
    let instructors = if comment_param.is_some() && viewer == target_uid {
        comment_instructors(&call, ctx.course.id, viewer).await?
    } else {
        Vec::new()
    };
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
        let peer_allowed = if is_published && asg.peer_reviews {
            if let Some(sid) = existing_active_id {
                sdb::assessment_request_by_keys(pool, sid, viewer, target_uid)
                    .await?
                    .is_some()
            } else {
                false
            }
        } else {
            false
        };
        if !peer_allowed {
            return Ok(unauthorized(&call));
        }
    }

    // Check provisional/final moderation & rubric pre-write guards BEFORE mutating DB
    let effective_provisional = is_provisional && asg.moderated_grading;
    let sga_opt = if effective_provisional {
        let loaded = canvas_db::speedgrader_rows::assignment_by_id(pool, asg.id).await?;
        if loaded.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        loaded
    } else {
        None
    };
    let effective_final = if effective_provisional && is_final {
        let sga = sga_opt.as_ref().unwrap();
        let mut sgperm = crate::routes::speedgrader::common::SgPerm::load(
            &call,
            &GroupScope {
                users: vec![UserId(viewer)],
                courses: vec![CourseId(ctx.course.id)],
                accounts: vec![AccountId(ctx.course.account_id), AccountId(ctx.course.root_account_id)],
                ..GroupScope::default()
            },
        )
        .await?;
        sgperm
            .ask(|p| crate::routes::speedgrader::common::permits_moderation(p, sga, viewer))
            .await?
    } else {
        false
    };

    if asg.moderated_grading && asg.grades_published_at.is_none() && !effective_provisional && needs_grade_perm {
        return Ok(unauthorized(&call));
    }

    // Validate `comment[file_ids]` & `comment[media_comment_id]` up front
    let comment_file_ids_req: Vec<i64> = comment_param
        .map(|cp| parse_i64_list_param(cp.get("file_ids")))
        .unwrap_or_default();
    let comment_media_id: Option<&str> = comment_param
        .and_then(|cp| cp.get("media_comment_id"))
        .and_then(Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let comment_media_type: Option<&str> = comment_param
        .and_then(|cp| cp.get("media_comment_type"))
        .and_then(Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let sanitized_api_comment: Option<String> = match comment_param
        .and_then(|cp| cp.get("text_comment"))
        .and_then(Param::text)
    {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if trimmed.contains('<') {
                Some(crate::user_content::sanitize(trimmed)?)
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    };
    let validated_comment_file_ids: Vec<i64> = if !comment_file_ids_req.is_empty() {
        let (all_ok, found_ids) =
            sg::check_comment_file_ids_attachable(pool, &comment_file_ids_req, viewer).await?;
        if !all_ok {
            return Ok(unauthorized(&call));
        }
        found_ids
    } else {
        vec![]
    };

    // Pre-validate `rubric_assessment` before any DB writes
    let rubric_plan = if let Some(Param::Hash(ra_param)) = call.params.value("rubric_assessment") {
        use canvas_db::speedgrader_rows as sgdb;
        if let Some(assoc) = sgdb::active_rubric_association_for_assignment(pool, asg.id).await? {
            if let Some(rubric) = sgdb::find_rubric(pool, assoc.rubric_id).await? {
                let criteria = parse_api_rubric_criteria(rubric.data.as_deref())?;
                let intersects = criteria.iter().any(|c| ra_param.contains_key(&c.id));
                if !intersects {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "invalid rubric_assessment" }),
                    )));
                }
                let outcome_extra_credit = flag_perm
                    .course_feature_enabled(ctx.course.id, "outcome_extra_credit")
                    .await?;
                let (ratings_ruby, total_score, replace_ratings, _wants_save, any_pts_or_cmt) =
                    build_api_rubric_ratings(&criteria, ra_param, outcome_extra_credit);
                Some((assoc, rubric.id, ratings_ruby, total_score, replace_ratings, any_pts_or_cmt))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let _raw_inc = includes_param(&call.params);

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

    // Step 1: `grade_student` (or provisional grade) when `submission[:grade] || submission[:excuse]`
    let mut graded_just_now = false;
    let mut provisional_grade_id: Option<i64> = None;
    let mut all_sub_ids: Vec<i64> = if effective_provisional {
        let sub = sg::find_or_create_submission_full(
            pool,
            ctx.course.id,
            asg.id,
            target_uid,
            asg.root_account_id,
            now,
        )
        .await?;
        if grade_truthy || excuse_bool {
            let grade_str = if excuse_bool {
                "EX"
            } else {
                grade_raw.and_then(Param::text).unwrap_or("")
            };
            let sga = sga_opt.as_ref().unwrap();
            let pg = match ensure_provisional_grade(
                pool,
                sga,
                ctx.course.id,
                sub.id,
                viewer,
                effective_final,
                Some((grade_str, prefer_points_over_scheme)),
                now,
            )
            .await
            {
                Ok(pg) => pg,
                // write-safety: the call's own error, before it writes; nothing earlier on this path wrote
                Err(e) => return grade_error_to_outcome(&call, e),
            };
            provisional_grade_id = Some(pg.id);
            graded_just_now = true;
        }
        vec![sub.id]
    } else if grade_truthy || excuse_truthy {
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
            request_id: &call.ctx.request_id(),
        };
        match crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::grade_student(pool, asg.id, target_uid, &opts, now)).await? {
            Ok(ids) => {
                graded_just_now = true;
                ids
            }
            // write-safety: the call's own error, before it writes; nothing earlier on this path wrote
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
            request_id: &call.ctx.request_id(),
        };
        match crate::routes::modules::module_action::with_module_actions(
            &call.ctx,
            sg::apply_status_and_sticker(pool, asg.id, &all_sub_ids, &ss_opts, now),
        )
        .await?
        {
            Ok(sg::StatusSave::Saved) => {}
            Ok(sg::StatusSave::Invalid(errors)) => return Ok(crate::api::error::record_invalid(&call, &errors)),
            Err(e) => return grade_error_to_outcome(&call, e).map_err(Fallback::after_write),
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

    // Step 2.5: Optional `rubric_assessment` (`submissions_api_controller.rb:998-1016`)
    if let Some((assoc, rubric_id, ratings_ruby, total_score, replace_ratings, any_pts_or_cmt)) =
        rubric_plan
    {
        use canvas_db::speedgrader_rows as sgdb;
        let sub_for_ra = sg::load_submission_by_id(pool, target_sub_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or(Fallback::AFTER_WRITE)?;
        let existing_ra = sgdb::find_rubric_assessment_by_key(
            pool,
            assoc.id,
            target_sub_id,
            "Submission",
            "grading",
            None,
        )
        .await?;
        let ra_score = if any_pts_or_cmt { total_score } else { None };
        let data_yaml = if replace_ratings {
            Some(canvas_core::yaml::encode_ruby(
                &canvas_core::yaml::RubyValue::Array(ratings_ruby),
            ))
        } else {
            existing_ra.as_ref().and_then(|r| r.data.clone())
        };
        let hide_points = assoc.hide_points.unwrap_or(false);
        if let Some(ref existing) = existing_ra {
            sgdb::update_rubric_assessment(
                pool,
                existing.id,
                replace_ratings,
                viewer,
                ra_score,
                data_yaml.as_deref(),
                sub_for_ra.attempt,
                hide_points,
                now,
            )
            .await?;
        } else {
            sgdb::insert_rubric_assessment(
                pool,
                target_uid,
                rubric_id,
                assoc.id,
                ra_score,
                data_yaml.as_deref(),
                target_sub_id,
                "Submission",
                "grading",
                viewer,
                sub_for_ra.attempt,
                hide_points,
                asg.root_account_id,
                now,
            )
            .await?;
        }
        sgdb::touch_submissions(pool, &[target_sub_id], now).await?;
        if viewer != target_uid {
            let content_posted = if post_manually {
                sub_for_ra.posted_at.is_some()
            } else {
                true
            };
            sdb::participate_submission(
                pool,
                target_sub_id,
                ctx.course.id,
                target_uid,
                asg.root_account_id,
                "rubric",
                "unread",
                content_posted,
                now,
            )
            .await?;
        }
        if assoc.use_for_grading == Some(true) && any_pts_or_cmt {
            if let Some(ts) = total_score {
                if sub_for_ra.score != Some(ts) {
                    let opts = GradeStudentOpts {
                        grader_id: viewer,
                        grade: None,
                        score: Some(ts),
                        excuse: None,
                        prefer_points_over_scheme: false,
                        sub_assignment_tag,
                        submission_type: None,
                        url: None,
                        body: None,
                        post_manually,
                        discussion_checkpoints_enabled,
                        grader_is_account_admin,
                        request_id: &call.ctx.request_id(),
                    };
                    match crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::grade_student(pool, asg.id, target_uid, &opts, now)).await? {
                        Ok(ids) => {
                            graded_just_now = true;
                            all_sub_ids = ids;
                        }
                        Err(e) => {
                            return grade_error_to_outcome(&call, e).map_err(Fallback::after_write);
                        }
                    }
                }
            }
        }
    }

    // Step 3: Optional `comment` (`submissions_api_controller.rb:1018-1043`)
    let mut comment_caused_post = false;
    if let Some(cp) = comment_param {
        let has_files = !validated_comment_file_ids.is_empty();
        let has_media = comment_media_id.is_some();
        let effective_comment: Option<&str> = if let Some(ref txt) = sanitized_api_comment {
            Some(txt.as_str())
        } else if has_media {
            Some("")
        } else if has_files {
            Some("Please see attached files.")
        } else {
            None
        };
        let is_group_comment = param_bool(cp.get("group_comment"));
        // the API builds the comment hash with `attempt: comment[:attempt]`, so the key is always set
        let has_attempt_key = true;
        let explicit_attempt = parse_i64_param(cp.get("attempt")).map(|n| n as i32);

        let is_instructor =
            grader_is_account_admin || sg::is_course_instructor(pool, ctx.course.id, viewer).await?;
        let author_name = sdb::find_active_user_short_name(pool, viewer).await?;

        if let Some(mid) = comment_media_id {
            if canvas_db::inbox_store::find_media_object_by_media_id(pool, mid)
                .await?
                .is_none()
            {
                let mtype = comment_media_type.unwrap_or("audio");
                let _ = canvas_db::inbox_store::create_media_object_for_user(
                    pool,
                    mid,
                    mtype,
                    viewer,
                    asg.root_account_id,
                    now,
                )
                .await?;
            }
        }

        let (comment_group_id, comment_targets) =
            if effective_comment.is_some() && is_group_comment && !effective_provisional {
                let (gid, members) =
                    sg::group_students(pool, ctx.course.id, asg.group_category_id, target_uid)
                        .await?;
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
                    .ok_or(crate::api::Fallback::AFTER_WRITE)?;
                (None, vec![s])
            };

        if let Some(comment_body) = effective_comment {
            if effective_provisional && provisional_grade_id.is_none() {
                let sga = sga_opt.as_ref().unwrap();
                // write-safety: its Err arm below answers AFTER_WRITE
                let pg = match ensure_provisional_grade(
                    pool,
                    sga,
                    ctx.course.id,
                    target_sub_id,
                    viewer,
                    effective_final,
                    None,
                    now,
                )
                .await
                {
                    Ok(pg) => pg,
                    Err(e) => {
                        return grade_error_to_outcome(&call, e).map_err(Fallback::after_write);
                    }
                };
                provisional_grade_id = Some(pg.id);
            }

            let att_ids_csv = if has_files {
                Some(
                    validated_comment_file_ids
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                )
            } else {
                None
            };

            for mut sub in comment_targets {
                let resubmitted =
                    sub.needs_grading() && sub.grade_matches_current_submission == Some(false);
                let hide_comments = if post_manually {
                    sub.posted_at.is_none() && sub.posted_comments_at.is_none()
                } else {
                    (sub.graded() || resubmitted) && sub.posted_at.is_none()
                };
                let mut hidden = if effective_provisional {
                    false
                } else {
                    hide_comments && is_admin_in_ctx
                };

                if !effective_provisional {
                    let causes_post =
                        sub.posted_at.is_none() && !post_manually && is_instructor;
                    if causes_post {
                        hidden = false;
                        comment_caused_post = true;
                        if let Err(e) = crate::routes::modules::module_action::with_module_actions(
                            &call.ctx,
                            sg::post_submission_for_comment(pool, asg.id, ctx.course.id, sub.id, now),
                        )
                        .await?
                        {
                            return grade_error_to_outcome(&call, e).map_err(Fallback::after_write);
                        }
                        sub.posted_at = Some(now);
                    }
                }

                let attempt = if has_attempt_key {
                    explicit_attempt
                } else if sub.workflow_state != "unsubmitted" {
                    sub.attempt
                } else {
                    None
                };

                let cid = sdb::insert_submission_comment(
                    pool,
                    sub.id,
                    ctx.course.id,
                    asg.root_account_id,
                    viewer,
                    author_name.as_deref(),
                    comment_body,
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
                sg::update_submission_comment_extras(
                    pool,
                    cid,
                    Some(att_ids_csv.as_deref().unwrap_or("")),
                    comment_media_id,
                    comment_media_type,
                    provisional_grade_id,
                )
                .await?;
                if effective_provisional {
                    canvas_db::speedgrader_rows::touch_submissions(pool, &[sub.id], now).await?;
                    let payload = json!({
                        "submission_comment_id": cid,
                        "provisional_grade_id": provisional_grade_id,
                    })
                    .to_string();
                    let _ = canvas_db::speedgrader_rows::create_moderation_event(
                        pool,
                        asg.id,
                        Some(sub.id),
                        viewer,
                        "submission_comment_created",
                        &payload,
                        now,
                    )
                    .await;
                } else {
                    let recipients: &[i64] = if viewer == sub.user_id {
                        &instructors
                    } else {
                        std::slice::from_ref(&sub.user_id)
                    };
                    // The broadcast sees the touched in-memory submission. Reloading
                    // here would also pick up the trigger's last_comment_at.
                    sub.updated_at = Some(now);
                    canvas_db::submission_callbacks::stream_comment_on_loaded(pool, &sub, recipients, now)
                        .await
                        .map_err(Fallback::after_write)?;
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
                    if sdb::any_notifications_exist(pool).await.unwrap_or(false) {
                        let notif_users = canvas_db::speedgrader_rows::users_by_ids(
                            pool,
                            &[viewer, sub.user_id],
                        )
                        .await
                        .unwrap_or_default();
                        let author_u = notif_users.iter().find(|u| u.id == viewer);
                        let student_u = notif_users.iter().find(|u| u.id == sub.user_id);
                        let author_full = author_u
                            .and_then(|u| u.name.as_deref())
                            .or(author_name.as_deref())
                            .unwrap_or("");
                        let author_short = author_u
                            .and_then(|u| u.short_name.as_deref())
                            .or(author_name.as_deref())
                            .unwrap_or("");
                        let student_short = student_u
                            .and_then(|u| u.short_name.as_deref())
                            .or_else(|| student_u.and_then(|u| u.name.as_deref()))
                            .unwrap_or("");
                        let sg_course = canvas_db::speedgrader_rows::course_by_id(pool, ctx.course.id)
                            .await
                            .ok()
                            .flatten();
                        let course_name = sg_course
                            .as_ref()
                            .and_then(|c| c.name.as_deref())
                            .unwrap_or("");
                        let course_code = sg_course
                            .as_ref()
                            .and_then(|c| c.course_code.as_deref())
                            .unwrap_or("");
                        let asg_title_owned = canvas_db::speedgrader_rows::assignment_by_id(pool, asg.id)
                            .await
                            .ok()
                            .flatten()
                            .and_then(|a| a.title)
                            .unwrap_or_default();
                        let asg_title = asg_title_owned.as_str();
                        let comments_posted = !hidden
                            && if post_manually {
                                sub.posted_at.is_some() || sub.posted_comments_at.is_some()
                            } else {
                                true
                            };
                        let _ = crate::notifications::send_submission_comment_notifications(
                            &call.ctx.app,
                            call.ctx.domain_root_account.id,
                            &call.origin,
                            &crate::notifications::SubmissionCommentNotif {
                                comment_id: cid,
                                submission_id: sub.id,
                                assignment_id: asg.id,
                                assignment_title: asg_title,
                                course_id: ctx.course.id,
                                course_name,
                                course_code,
                                root_account_id: asg.root_account_id,
                                student_id: sub.user_id,
                                student_short_name: student_short,
                                anonymous_id: sub.anonymous_id.as_deref(),
                                author_id: viewer,
                                author_name: author_full,
                                author_short_name: author_short,
                                author_email: "",
                                author_is_instructor: is_instructor,
                                author_anonymous_id: None,
                                anonymize_students: asg.anonymous_grading.unwrap_or(false),
                                anonymize_author: asg.anonymous_peer_reviews,
                                comment_text: comment_body,
                                media_comment: has_media,
                                assignment_published: is_published,
                                course_available: ctx.course.workflow_state == "available",
                                comments_posted,
                                student_can_read_course: true,
                            },
                            now,
                        )
                        .await;
                    }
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
        asg.has_sub_assignments
            || asg
                .submission_types
                .as_deref()
                .is_some_and(|t| t.contains("discussion_topic")),
        target_sub_id,
        &all_sub_ids,
        is_anon,
        effective_provisional,
    )
    .await.map_err(Fallback::after_write)
}

/// Mirror `Submission` `after_save` delayed jobs (`app/models/submission.rb`):
/// - `touch_graders` -> `Course#clear_todo_list_cache_later(:admins)` (15s future singleton)
/// - `update_assignment` -> `Submission#context_module_action` (immediate singleton)
pub(crate) async fn enqueue_submission_save_jobs(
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
        .map_err(Fallback::after_write)?;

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
            .map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// Mirror `Submission#find_or_create_provisional_grade!` & `ModeratedGrading::ProvisionalGrade` callbacks.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ensure_provisional_grade(
    pool: &canvas_db::PgPool,
    sga: &canvas_db::speedgrader_rows::SgAssignment,
    course_id: i64,
    sub_id: i64,
    scorer_id: i64,
    is_final: bool,
    grade_input: Option<(&str, bool)>,
    now: chrono::NaiveDateTime,
) -> Result<canvas_db::speedgrader_rows::ProvisionalGradeRow, GradeError> {
    use crate::routes::speedgrader::common as sgc;
    use canvas_db::speedgrader_rows as sgdb;

    let pgs = sgdb::provisional_grades_for_submission(pool, sub_id).await?;
    let existing = if is_final {
        pgs.iter().find(|p| p.r#final).cloned()
    } else {
        pgs.iter()
            .find(|p| !p.r#final && p.scorer_id == scorer_id)
            .cloned()
    };

    if existing.is_none() {
        if is_final && !pgs.iter().any(|p| !p.r#final) {
            return Err(GradeError::BadRequest(
                "Cannot give a final mark for a student with no other provisional grades".into(),
            ));
        }
        if !is_final {
            let graders = sgdb::moderation_graders_for_assignment(pool, sga.id).await?;
            // `ensure_grader_can_adjudicate`: taking a slot raises
            // `MaxGradersReachedError` once `provisional_moderation_graders`
            // (slot holders but the final grader) reach `grader_count`; the final
            // grader is exempt. After that the per-submission check passes.
            let is_final_grader = sga.final_grader_id == Some(scorer_id);
            let holds_slot = graders.iter().any(|g| g.user_id == scorer_id && g.slot_taken);
            let provisional = graders
                .iter()
                .filter(|g| g.slot_taken && Some(g.user_id) != sga.final_grader_id)
                .count() as i32;
            if !is_final_grader && !holds_slot && provisional >= sga.grader_count {
                return Err(GradeError::Forbidden(
                    "The maximum number of graders has been reached for this assignment.".into(),
                ));
            }
            if let Some(g) = graders.iter().find(|g| g.user_id == scorer_id) {
                if !g.slot_taken {
                    // write-safety: Rails' rerun finds the slot taken
                    sgdb::update_moderation_grader_slot(pool, g.id, true, now).await?;
                }
            } else {
                let existing_ids: Vec<String> =
                    graders.iter().map(|g| g.anonymous_id.clone()).collect();
                let anon = sgc::generate_anonymous_id(&existing_ids);
                // write-safety: Rails' rerun finds the grader
                sgdb::create_moderation_grader(pool, sga.id, scorer_id, &anon, true, now).await?;
            }
        }
    }

    let (pg, created) = if let Some((grade_str, prefer_points_over_scheme)) = grade_input {
        let ga = sg::load_grading_assignment(pool, sga.id)
            .await?
            .ok_or(GradeError::NotFound)?;
        let gc = sg::load_grading_course(pool, course_id)
            .await?
            .ok_or(GradeError::NotFound)?;
        let gs = sg::resolve_grading_standard_or_default(pool, &ga, &gc, now).await?;
        let (computed_grade, computed_score) = sg::compute_grade_and_score(
            Some(grade_str),
            None,
            ga.points_possible,
            ga.grading_type.as_deref().unwrap_or("points"),
            &gs,
            prefer_points_over_scheme,
        );
        if let Some(ex) = existing {
            let updated = sgdb::update_provisional_grade_score(
                pool,
                ex.id,
                computed_score,
                computed_grade.as_deref(),
                Some(now),
                now,
            )
            .await?;
            (updated, false)
        } else {
            let inserted = sgdb::insert_provisional_grade(
                pool,
                sub_id,
                scorer_id,
                is_final,
                computed_score,
                computed_grade.as_deref(),
                Some(now),
                Some(sga.anonymous_grading),
                now,
            )
            .await?;
            (inserted, true)
        }
    } else if let Some(ex) = existing {
        return Ok(ex);
    } else {
        let inserted = sgdb::insert_provisional_grade(
            pool,
            sub_id,
            scorer_id,
            is_final,
            None,
            None,
            None,
            Some(sga.anonymous_grading),
            now,
        )
        .await?;
        (inserted, true)
    };

    sgdb::touch_submissions(pool, &[sub_id], now).await?;
    sgdb::delete_non_permanent_moderation_ignores(pool, sga.id).await?;
    if sga.moderated_grading || sga.anonymous_grading {
        let ev = if created {
            "provisional_grade_created"
        } else {
            "provisional_grade_updated"
        };
        let payload = json!({
            "provisional_grade_id": pg.id,
            "grade": pg.grade,
            "score": pg.score,
            "final": pg.r#final,
        })
        .to_string();
        let _ = sgdb::create_moderation_event(
            pool,
            sga.id,
            Some(sub_id),
            scorer_id,
            ev,
            &payload,
            now,
        )
        .await;
    }
    Ok(pg)
}

#[allow(clippy::too_many_arguments)]
async fn render_updated_submission_json(
    call: &Call,
    ctx: &super::CourseOrSection,
    asg_id: i64,
    preload_checkpoints: bool,
    target_sub_id: i64,
    all_sub_ids: &[i64],
    anonymize_user_id: bool,
    include_provisional_grades: bool,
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
    let mut extras =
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

    // Save & clear `media_comment_id` on comments so `submissions_ext.rs` does not
    // return `Unported("submission_comment media_comment")` after DB mutation; we inject
    // `"media_comment"` directly into each serialized comment object below.
    let mut saved_comment_media: HashMap<i64, (String, Option<String>, Option<i64>)> =
        HashMap::new();
    for comments in extras.comments_by_submission.values_mut() {
        for c in comments.iter_mut() {
            if let (Some(mid), Some(_)) = (&c.media_comment_id, &c.media_comment_type) {
                if !mid.trim().is_empty() {
                    let mid_owned = c.media_comment_id.take().unwrap();
                    saved_comment_media.insert(
                        c.id,
                        (mid_owned, c.media_comment_type.clone(), c.author_id),
                    );
                }
            }
        }
    }

    let (mut gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    gscope.accounts.push(AccountId(domain_root));
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;
    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;

    let mut all_inc = includes.clone();
    all_inc.retain(|s| s != "submission_comments");

    let (mut obj, file_assoc_access) = perm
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
            let faa = p.feature_enabled(AccountId(domain_root), "file_association_access");
            Ok::<_, canvas_serializers::Unported>((main, faa))
        })
        .await??;

    // Inject `media_comment` onto any comments whose media_comment_id was saved above
    if !saved_comment_media.is_empty() {
        if let Some(Value::Array(comments_arr)) = obj.get_mut("submission_comments") {
            for item in comments_arr.iter_mut() {
                if let Some(cm) = item.as_object_mut() {
                    if let Some(cid) = cm.get("id").and_then(Value::as_i64) {
                        if let Some((mid, mtype, author_id)) = saved_comment_media.get(&cid) {
                            let loc = file_assoc_access.then(|| format!("submission_comment_{cid}"));
                            cm.insert(
                                "media_comment".into(),
                                build_media_comment_json(
                                    &call.origin,
                                    author_id.unwrap_or(viewer),
                                    mid,
                                    mtype.as_deref(),
                                    None,
                                    loc.as_deref(),
                                ),
                            );
                        }
                    }
                }
            }
        }
    }

    // Inject `provisional_grades` when `submission[provisional]` is set
    if include_provisional_grades {
        use crate::routes::speedgrader::common as sgc;
        use canvas_db::speedgrader_rows as sgdb;
        if let Some(sga) = sgdb::assignment_by_id(pool, asg_id).await? {
            let graders = sgdb::moderation_graders_for_assignment(pool, asg_id).await?;
            let grader_anon: HashMap<i64, String> = graders
                .iter()
                .map(|g| (g.user_id, g.anonymous_id.clone()))
                .collect();
            let avatars =
                sgc::account_service_enabled(pool, ctx.course.account_id, "avatars").await?;
            let anon_students = sgc::anonymize_students(pool, &sga).await?;
            let all_comments = sgdb::all_comments_for_submissions(pool, &sub_ids_to_load).await?;
            let mut user_ids = vec![viewer];
            user_ids.extend(all_comments.iter().filter_map(|c| c.author_id));
            let mut subs_by_id = HashMap::new();
            let mut pgs_by_sub = HashMap::new();
            for &sid in &sub_ids_to_load {
                if let Some(s) = sgdb::find_submission_by_id(pool, sid).await? {
                    user_ids.push(s.user_id);
                    subs_by_id.insert(sid, s);
                }
                let pgs = sgdb::provisional_grades_for_submission(pool, sid).await?;
                for pg in &pgs {
                    user_ids.push(pg.scorer_id);
                }
                pgs_by_sub.insert(sid, pgs);
            }
            let users_by_id = sgc::map_by_id(
                sgdb::users_by_ids(pool, &sgc::unique_i64s(user_ids)).await?,
                |u| u.id,
            );
            let sg_scope = GroupScope {
                users: vec![UserId(viewer)],
                courses: vec![CourseId(ctx.course.id)],
                accounts: vec![
                    AccountId(ctx.course.account_id),
                    AccountId(ctx.course.root_account_id),
                ],
                ..GroupScope::default()
            };
            let mut sgperm = sgc::SgPerm::load(call, &sg_scope).await?;
            let (main_pgs, all_pgs_map) = sgperm
                .ask(|p| {
                    let can_mod = sgc::permits_moderation(p, &sga, viewer);
                    let can_see_names =
                        sgc::can_view_student_names(p, &sga, viewer, anon_students);
                    let can_see_graders = sgc::can_view_other_grader_identities(p, &sga, viewer);
                    let build_pgs = |sid: i64, with_comments: bool| -> Vec<Value> {
                        let Some(sub) = subs_by_id.get(&sid) else {
                            return vec![];
                        };
                        let mut pgs: Vec<&sgdb::ProvisionalGradeRow> = pgs_by_sub
                            .get(&sid)
                            .map(|v| {
                                v.iter()
                                    .filter(|pg| can_mod || pg.scorer_id == viewer)
                                    .collect()
                            })
                            .unwrap_or_default();
                        pgs.sort_by_key(|pg| (pg.r#final, pg.created_at, pg.id));
                        let student_anon =
                            HashMap::from([(sub.user_id, sub.anonymous_id.clone())]);
                        let sub_comments: Vec<&sgdb::SgCommentRow> = all_comments
                            .iter()
                            .filter(|c| c.submission_id == Some(sid))
                            .collect();
                        let sg_url = if can_see_names {
                            format!(
                                "{}/courses/{}/gradebook/speed_grader?assignment_id={}&student_id={}",
                                call.origin, sga.context_id, sga.id, sub.user_id
                            )
                        } else {
                            let anon = sub.anonymous_id.as_deref().unwrap_or("");
                            format!(
                                "{}/courses/{}/gradebook/speed_grader?anonymous_id={anon}&assignment_id={}",
                                call.origin, sga.context_id, sga.id
                            )
                        };
                        pgs.into_iter()
                            .map(|pg| {
                                let mut m = sgc::provisional_grade_attributes(pg, sub);
                                m.insert("speedgrader_url".into(), json!(sg_url));
                                if with_comments {
                                    let pg_cmts: Vec<&sgdb::SgCommentRow> = sub_comments
                                        .iter()
                                        .copied()
                                        .filter(|c| {
                                            c.provisional_grade_id == Some(pg.id)
                                                || c.provisional_grade_id.is_none()
                                        })
                                        .collect();
                                    let cjson = sgc::anonymous_moderated_submission_comments_json(
                                        p,
                                        &sga,
                                        &pg_cmts,
                                        viewer,
                                        avatars,
                                        anon_students,
                                        &ek,
                                        &student_anon,
                                        &grader_anon,
                                        &users_by_id,
                                    );
                                    m.insert("submission_comments".into(), Value::Array(cjson));
                                }
                                if !can_see_graders {
                                    m.shift_remove("scorer_id");
                                    let anon = grader_anon.get(&pg.scorer_id).cloned();
                                    m.insert("anonymous_grader_id".into(), json!(anon));
                                }
                                Value::Object(m)
                            })
                            .collect()
                    };
                    let main_v = build_pgs(target_sub_id, true);
                    let mut per_sub = HashMap::new();
                    for &sid in all_sub_ids {
                        per_sub.insert(sid, build_pgs(sid, false));
                    }
                    (main_v, per_sub)
                })
                .await?;
            obj.insert("provisional_grades".into(), Value::Array(main_pgs));
            if let Some(Value::Array(all_arr)) = obj.get_mut("all_submissions") {
                for (idx, item) in all_arr.iter_mut().enumerate() {
                    if let (Some(&sid), Some(m)) = (all_sub_ids.get(idx), item.as_object_mut()) {
                        if let Some(pgs) = all_pgs_map.get(&sid) {
                            m.insert("provisional_grades".into(), Value::Array(pgs.clone()));
                        }
                    }
                }
            }
        }
    }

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

fn parse_submitted_at(raw: &str) -> Option<chrono::NaiveDateTime> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S%.f %z",
    ] {
        if let Ok(dt) = chrono::DateTime::parse_from_str(s, fmt) {
            return Some(dt.naive_utc());
        }
    }
    let stripped = s.strip_suffix(" UTC").unwrap_or(s);
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(stripped, fmt) {
            return Some(ndt);
        }
    }
    None
}

/// Port of `Attachment.copy_attachments_to_submissions_folder(course, attachments)`.
async fn copy_attachments_to_submissions_folder(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_name: &str,
    fallback_root_account_id: i64,
    attachments: &[sg::SubmitAttachmentRow],
    now: chrono::NaiveDateTime,
) -> Result<Vec<i64>, canvas_db::Error> {
    let mut out = Vec::with_capacity(attachments.len());
    for att in attachments {
        let in_subs_folder = att
            .folder_submission_context_code
            .as_deref()
            .is_some_and(|s| !s.is_empty());
        if in_subs_folder && !sg::attachment_used_in_submission_history(pool, course_id, att).await? {
            out.push(att.id);
            continue;
        }
        let Some(ctx_type) = att.context_type.as_deref() else {
            out.push(att.id);
            continue;
        };
        let Some(ctx_id) = att.context_id else {
            out.push(att.id);
            continue;
        };
        if ctx_type != "User" && ctx_type != "Group" {
            out.push(att.id);
            continue;
        }
        let target_folder_id = sg::get_or_create_submissions_folder(
            pool,
            ctx_type,
            ctx_id,
            att.root_account_id.unwrap_or(fallback_root_account_id),
            course_id,
            course_name,
            now,
        )
        .await?;
        let key = crate::routes::migrations::cc_create_key(&format!("attachment_{}", att.id), "", false);
        let new_id = canvas_db::assignments_store::copy_attachment_to_folder(
            pool, att.id, ctx_type, ctx_id, target_folder_id, att.root_account_id.unwrap_or(fallback_root_account_id),
            false, &key, &crate::file_store::generate_uuid(), now,
        )
        .await?;
        let copy = canvas_db::files_store::attachment_by_id(pool, new_id)
            .await?
            .ok_or(canvas_db::Error::RowNotFound)?;
        crate::file_store::handle_duplicates(pool, &copy, "rename", None, now).await?;
        canvas_db::files_store::touch_context(pool, ctx_type, ctx_id, now).await?;
        out.push(new_id);
    }
    Ok(out)
}

fn extract_submission_attachment_ids(
    sub_map: Option<&indexmap::IndexMap<String, Param>>,
) -> Vec<i64> {
    let Some(h) = sub_map else {
        return vec![];
    };
    let mut raw_ids: Vec<String> = Vec::new();
    match h.get("file_ids") {
        Some(Param::List(items)) => {
            for item in items {
                if let Some(t) = item.text() {
                    raw_ids.push(t.to_string());
                }
            }
        }
        Some(Param::Hash(map)) => {
            let mut pairs: Vec<(usize, String)> = map
                .iter()
                .filter_map(|(k, v)| Some((k.parse::<usize>().ok()?, v.text()?.to_string())))
                .collect();
            pairs.sort_by_key(|(k, _)| *k);
            raw_ids.extend(pairs.into_iter().map(|(_, v)| v));
        }
        _ => {
            if let Some(csv) = h.get("attachment_ids").and_then(Param::text) {
                for part in csv.split(',') {
                    let t = part.trim();
                    if !t.is_empty() {
                        raw_ids.push(t.to_string());
                    }
                }
            }
        }
    }
    raw_ids
        .into_iter()
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect()
}

/// `api_user_content(hash["body"], context, user, location: attempt.asset_string)`.
async fn submission_body_json(call: &Call, course_id: i64, viewer: i64, body: &str, sub_id: i64) -> Result<String, Fallback> {
    let location = format!("submission_{sub_id}");
    let c = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: Some(("courses", course_id)),
        location: Some(&location),
        viewer: Some(viewer),
        is_public: false,
    };
    crate::user_content::rewrite(call, body, &c).await
}

fn build_media_comment_json(
    origin: &str,
    viewer: i64,
    media_id: &str,
    media_type: Option<&str>,
    display_name: Option<&str>,
    location: Option<&str>,
) -> Value {
    let raw_mt = media_type.unwrap_or("video").to_ascii_lowercase();
    let convert_mt = if raw_mt.starts_with("audio") {
        "audio"
    } else if raw_mt.starts_with("video") {
        "video"
    } else {
        raw_mt.as_str()
    };
    let enc_id: String = form_urlencoded::byte_serialize(media_id.as_bytes()).collect();
    let url = if let Some(loc) = location {
        let enc_loc: String = form_urlencoded::byte_serialize(loc.as_bytes()).collect();
        format!(
            "{origin}/users/{viewer}/media_download?entryId={enc_id}&location={enc_loc}&redirect=1&type=mp4"
        )
    } else {
        format!("{origin}/users/{viewer}/media_download?entryId={enc_id}&redirect=1&type=mp4")
    };
    json!({
        "content-type": format!("{convert_mt}/mp4"),
        "display_name": display_name,
        "media_id": media_id,
        "media_type": convert_mt,
        "url": url,
    })
}

fn parse_allowed_extensions(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return vec![];
    };
    if let Ok(canvas_core::yaml::Value::Array(items)) = canvas_core::yaml::decode(s) {
        return items
            .into_iter()
            .filter_map(|v| match v {
                canvas_core::yaml::Value::Str(x) => Some(x.trim().to_ascii_lowercase()),
                _ => None,
            })
            .filter(|x| !x.is_empty())
            .collect();
    }
    s.split(',')
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn create_submission_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    is_api: bool,
    wants_json: bool,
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
        return Err(Fallback::LOGIN_REQUIRED);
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

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let existing_any = sg::load_submission_any_state(pool, asg.id, submission_uid).await?;
    let existing_active_id = existing_any
        .as_ref()
        .filter(|s| s.workflow_state != "deleted")
        .map(|s| s.id);

    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: vec![asg.id],
        submissions: existing_active_id.into_iter().collect(),
        users: vec![viewer, submission_uid],
        viewer: Some(submission_uid),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let asg_row = &rows.assignments[&asg.id];
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(submission_uid), domain_root);
    gscope.users.push(UserId(viewer));
    gscope.accounts.push(AccountId(domain_root));
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;

    let synth_sub = PolicySubmission {
        id: existing_any.as_ref().map(|s| s.id).unwrap_or(0),
        assignment_id: asg.id,
        course_id: CourseId(ctx.course.id),
        user_id: UserId(submission_uid),
        workflow_state: existing_any
            .as_ref()
            .map(|s| s.workflow_state.clone())
            .unwrap_or_else(|| "unsubmitted".into()),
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
        can_submit,
        can_update_asg,
        can_grade_sub,
        visible_to_target,
        is_published,
        locked_for_student,
        effective_due_date,
        post_manually,
        discussion_checkpoints_enabled,
        confetti_enabled,
    ) = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let pa = &p.facts.coursework.assignments[&asg.id];
            let sub_fact = existing_active_id
                .and_then(|id| p.facts.coursework.submissions.get(&id))
                .unwrap_or(&synth_sub);
            let can_sub = p.grants(pa, Some(UserId(submission_uid)), "submit");
            let can_upd = p.grants(pa, Some(UserId(viewer)), "update");
            let can_grd = p.grants(sub_fact, Some(UserId(viewer)), "grade");
            let vis = av.assignment_visible_to_user(asg_row, Some(submission_uid));
            let lock_info = av.assignment_lock_info(asg_row);
            let (_, _, eff_due) = av.overridden_dates_for(asg_row, Some(submission_uid));
            let pm = assignment_post_manually(&av, asg_row);
            let dcp = p.feature_enabled(AccountId(ctx.course.account_id), "discussion_checkpoints");
            let conf = p.feature_enabled(AccountId(domain_root), "confetti_for_assignments");
            (can_sub, can_upd, can_grd, vis, pa.published(), lock_info, eff_due, pm, dcp, conf)
        })
        .await?;

    if !can_submit {
        if !is_api && !wants_json {
            return Err(Fallback::unauthorized_at(
                crate::page::error_pages::ErrorAt::new("Course", ctx.course.id, Some("assignments")),
            ));
        }
        return Ok(unauthorized(&call));
    }

    let submitted_at_raw = sub_map
        .and_then(|h| h.get("submitted_at"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty());
    let has_submitted_at = submitted_at_raw.is_some();
    if explicit_user_id.is_some() || has_submitted_at {
        // Mirror `submissions_controller.rb:247-258`:
        // `user_sub = @assignment.submissions.find_by(user: user_id)` —
        // if `user_id` is nil, `students_with_visibility.where(id: nil)` is false -> 403!
        if explicit_user_id.is_none() {
            return Ok(unauthorized(&call));
        }
        if existing_active_id.is_none() && !visible_to_target {
            return Ok(unauthorized(&call));
        }
        if !can_grade_sub {
            return Ok(unauthorized(&call));
        }
    }

    let asg_redirect_url = format!("{}/courses/{}/assignments/{}", call.origin, ctx.course.id, asg.id);

    // `if @assignment.locked_for?(@submission_user) && !@assignment.grants_right?(@current_user, :update)`
    if matches!(locked_for_student, Ok(Some(_))) && !can_update_asg {
        if is_api || wants_json {
            return Ok(unauthorized(&call));
        }
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &asg_redirect_url,
            "notice",
            "You can't submit an assignment when it is locked",
            true,
        );
    }

    let st_opt = sub_map
        .and_then(|h| h.get("submission_type"))
        .and_then(Param::text)
        .filter(|s| !s.is_empty());
    let raw_body = sub_map.and_then(|h| h.get("body")).and_then(Param::text);
    let mut uploaded_names: Vec<String> = Vec::new();

    // `valid_text_entry?` (runs before `process_api_submission_params` in Rails)
    if st_opt == Some("online_text_entry") && raw_body.is_none_or(|b| b.trim().is_empty()) {
        if is_api || wants_json {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Text entry submission cannot be empty" }),
            )));
        }
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &asg_redirect_url,
            "error",
            "Text entry submission cannot be empty",
            true,
        );
    }

    if is_api {
        let st = st_opt.unwrap_or("");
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
        let missing = req_fields
            .iter()
            .any(|f| sub_map.and_then(|h| h.get(*f)).is_none());
        if missing {
            let req_list: Vec<String> = req_fields
                .iter()
                .map(|p| format!("submission[{p}]"))
                .collect();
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
    } else {
        if st_opt == Some("online_upload") && has_non_empty_uploaded_attachments(call.params.value("attachments")) {
            uploaded_names = uploaded_data_names(call.params.value("attachments")).unwrap_or_default();
        }
        if st_opt == Some("media_recording")
            && sub_map
                .and_then(|h| h.get("media_comment_id"))
                .and_then(Param::text)
                .is_none_or(|s| s.trim().is_empty())
        {
            if wants_json {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "There was no media recording in the submission" }),
                )));
            }
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx,
                &asg_redirect_url,
                "error",
                "There was no media recording in the submission",
                true,
            );
        }
        if st_opt == Some("student_annotation")
            && sub_map
                .and_then(|h| h.get("annotatable_attachment_id"))
                .and_then(Param::text)
                .is_none_or(|s| s.trim().is_empty())
        {
            if wants_json {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Student Annotation submissions require an annotatable_attachment_id to submit" }),
                )));
            }
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx,
                &asg_redirect_url,
                "error",
                "Student Annotation submissions require an annotatable_attachment_id to submit",
                true,
            );
        }
        if !is_published {
            if wants_json {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "You can't submit an assignment when it is unpublished" }),
                )));
            }
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx,
                &asg_redirect_url,
                "error",
                "You can't submit an assignment when it is unpublished",
                true,
            );
        }
        if !st_opt.is_some_and(|st| assignment_accepts_submission_type(asg.submission_types.as_deref(), st)) {
            if wants_json {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Assignment does not accept this submission type" }),
                )));
            }
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx,
                &asg_redirect_url,
                "error",
                "Assignment does not accept this submission type",
                true,
            );
        }
    }

    // Resolve group for attachment lookup & validation
    let (group_id, _) =
        sg::group_students(pool, ctx.course.id, asg.group_category_id, submission_uid).await?;
    let req_att_ids = extract_submission_attachment_ids(sub_map);
    let found_atts =
        sg::lookup_submission_attachments(pool, submission_uid, group_id, &req_att_ids).await?;

    if is_api && st_opt == Some("online_upload") && found_atts.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "No valid file ids given" }),
        )));
    }

    let meta = sg::load_assignment_submit_meta(pool, asg.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let notifier = crate::routes::lti::Notifier::for_ctx(&call.ctx).await?;
    if meta.has_asset_processors {
        crate::routes::lti::asset_processor_delivery_precheck(&notifier, asg.id).await?;
    }
    if !is_api && st_opt == Some("online_upload") {
        let allowed_exts = parse_allowed_extensions(meta.allowed_extensions.as_deref());
        if !allowed_exts.is_empty() {
            let disallowed = found_atts.iter().any(|a| {
                let name = a
                    .display_name
                    .as_deref()
                    .or(a.filename.as_deref())
                    .unwrap_or("");
                let ext = name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                !allowed_exts.contains(&ext)
            });
            let disallowed_name = uploaded_names.iter().any(|n| {
                let ext = n.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                !allowed_exts.contains(&ext)
            });
            if disallowed || disallowed_name {
                if wants_json {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "message": "Invalid file type" }),
                    )));
                }
                return crate::routes::auth::session_cookie::flash_redirect(
                    &call.ctx,
                    &asg_redirect_url,
                    "error",
                    "Invalid file type",
                    true,
                );
            }
        }
    }

    // `valid_resource_link_lookup_uuid?`
    let resource_link_uuid = sub_map
        .and_then(|h| h.get("resource_link_lookup_uuid"))
        .and_then(Param::text);
    if let Some(uuid) = resource_link_uuid {
        if !sg::lti_resource_link_exists(pool, ctx.course.id, uuid).await? {
            if is_api || wants_json {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": "Resource link not found for given `resource_link_lookup_uuid`" }),
                )));
            }
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx,
                &asg_redirect_url,
                "error",
                "Resource link not found for given `resource_link_lookup_uuid`",
                true,
            );
        }
    }

    // `process_incoming_html_content(body)`, then `sanitize_field :body` on save.
    let ucreq = crate::user_content::Req::from(&call);
    let clean_body = match raw_body {
        Some(raw) => {
            let raw = crate::user_content::process_incoming(&ucreq, raw).await?;
            Some(crate::user_content::sanitize(&raw)?)
        }
        None => None,
    };
    let associations = crate::user_content::plan_associations(
        &ucreq,
        clean_body.as_deref(),
        &crate::user_content::Owner {
            class: "Submission",
            id: None,
            context: None,
            root_account_id: Some(asg.root_account_id),
            concern: None,
        },
        Some(submission_uid),
    )
    .await?;
    if let Some(b) = clean_body.as_deref().filter(|b| !b.trim().is_empty()) {
        submission_body_json(&call, ctx.course.id, viewer, b, 0).await?;
    }

    // Parse `submitted_at` if present
    let parsed_submitted_at = match submitted_at_raw {
        Some(raw) => match parse_submitted_at(raw) {
            Some(dt) => Some(dt),
            None => {
                return Err(Fallback::raised("ArgumentError", "invalid date".to_string()));
            }
        },
        None => None,
    };

    // Resolve comment & group_comment (`submission[comment]` overrides `comment[text_comment]`)
    let raw_comment_text = if let Some(sc) = sub_map.and_then(|h| h.get("comment")).and_then(Param::text) {
        Some(sc)
    } else if is_api {
        match call.params.value("comment") {
            Some(Param::Hash(ch)) => ch.get("text_comment").and_then(Param::text),
            _ => None,
        }
    } else {
        None
    };
    let sanitized_create_comment = match raw_comment_text {
        Some(c) if c.contains('<') => Some(crate::user_content::sanitize(c)?),
        Some(c) => Some(c.to_string()),
        None => None,
    };
    let comment_text = sanitized_create_comment.as_deref();
    let group_comment = sub_map.is_some_and(|h| param_bool(h.get("group_comment")));

    // Check `url` validation BEFORE copying attachments (so invalid URL doesn't copy files!)
    let raw_url = sub_map.and_then(|h| h.get("url")).and_then(Param::text);
    if let Some(u) = raw_url {
        if sg::validate_and_normalize_url(u).is_err() {
            if wants_json {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "url": [{ "attribute": "url", "message": "is not a valid URL", "type": "is not a valid URL" }] } }),
                )));
            }
            return crate::routes::auth::session_cookie::flash_redirect(
                &call.ctx,
                &asg_redirect_url,
                "error",
                "Invalid URL",
                true,
            );
        }
    }

    // Copy attachments to submissions folder (`Attachment.copy_attachments_to_submissions_folder`)
    let copied_att_ids = if found_atts.is_empty() {
        vec![]
    } else {
        let course_name = canvas_db::files_store::find_course(pool, ctx.course.id)
            .await?
            .and_then(|c| c.name)
            .unwrap_or_default();
        copy_attachments_to_submissions_folder(
            pool,
            ctx.course.id,
            &course_name,
            asg.root_account_id,
            &found_atts,
            now,
        )
        .await.map_err(Fallback::after_write)?
    };

    let annotatable_att_id = parse_i64_param(sub_map.and_then(|h| h.get("annotatable_attachment_id")));
    let submit_opts = sg::SubmitHomeworkOpts {
        submission_type: st_opt,
        body: clean_body.as_deref(),
        url: raw_url,
        attachment_ids: Some(copied_att_ids),
        media_comment_id: sub_map
            .and_then(|h| h.get("media_comment_id"))
            .and_then(Param::text),
        media_comment_type: sub_map
            .and_then(|h| h.get("media_comment_type"))
            .and_then(Param::text),
        submitted_at: parsed_submitted_at,
        comment: comment_text,
        group_comment,
        eula_agreement_timestamp: sub_map
            .and_then(|h| h.get("eula_agreement_timestamp"))
            .and_then(Param::text),
        resource_link_lookup_uuid: resource_link_uuid,
        annotatable_attachment_id: annotatable_att_id,
        effective_due_date,
        post_manually,
        discussion_checkpoints_enabled,
        encryption_key: &ek,
        request_id: &call.ctx.request_id(),
    };

    if !meta.annotation_matches(&submit_opts) {
        return Err(Fallback::raised("RuntimeError", "Invalid Attachment".into()));
    }
    let res = match crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::submit_homework(pool, asg.id, submission_uid, &submit_opts, now)).await? {
        Ok(r) => r,
        Err(e) => return grade_error_to_outcome(&call, e).map_err(Fallback::after_write),
    };
    crate::routes::lti::notify_asset_processors(&notifier, asg.id, res.primary_sub_id).await.map_err(crate::routes::lti::after_notify)?;
    associations.apply(&ucreq, res.primary_sub_id).await?;

    enqueue_submission_save_jobs(pool, ctx.course.id, &res.all_sub_ids, now).await?;

    // `log_asset_access(@assignment, "assignments", @assignment_group, "submit")`
    // (no `@assignment_group` here, so "unknown")
    canvas_db::asset_access::log_submit_assignment(pool, viewer, ctx.course.id, asg.root_account_id, asg.id, now)
        .await?;

    let tardiness = if res.primary_late {
        2
    } else if res.primary_cached_due_date.is_none() {
        0
    } else {
        1
    };
    let assignment_url = if res.primary_late || !confetti_enabled {
        format!(
            "{}/courses/{}/assignments/{}?submitted={}",
            call.origin, ctx.course.id, asg.id, tardiness
        )
    } else {
        format!(
            "{}/courses/{}/assignments/{}?confetti=true&submitted={}",
            call.origin, ctx.course.id, asg.id, tardiness
        )
    };

    if !wants_json {
        return Ok(crate::redirect::found(&assignment_url));
    }

    let should_redirect = param_ruby_truthy(call.params.value("should_redirect_to_assignment"))
        || sub_map.is_some_and(|h| param_ruby_truthy(h.get("should_redirect_to_assignment")));
    if should_redirect {
        return Ok(call.enc.render(
            StatusCode::CREATED,
            json!({ "redirect_url": assignment_url }),
        ));
    }

    if is_api {
        let mut includes = vec!["submission_comments".to_string(), "attachments".to_string()];
        for extra in includes_param(&call.params) {
            if !includes.contains(&extra) {
                includes.push(extra);
            }
        }
        let need2 = AssignmentNeed {
            course: Some(ctx.course.id),
            assignments: vec![asg.id],
            submissions: vec![res.primary_sub_id],
            viewer: Some(viewer),
            include_visibility: has_str(&includes, "visibility"),
            include_peer_review: has_str(&includes, "peer_review_submissions"),
            ..AssignmentNeed::default()
        };
        let tmp_rows = AssignmentRows::load(pool, &need2, domain_root, now).await?;
        let extras_need = SubmissionExtrasNeed {
            submissions: vec![res.primary_sub_id],
            assignments: vec![asg.id],
            include_comments: true,
            include_attachments: true,
            include_history: has_str(&includes, "submission_history"),
            viewer: Some(viewer),
            ..SubmissionExtrasNeed::default()
        };
        let extras =
            SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root)
                .await?;
        let mut rows2 = if extras.extra_user_ids.is_empty() {
            tmp_rows
        } else {
            let mut need3 = need2;
            need3.users = extras.extra_user_ids.iter().copied().collect();
            AssignmentRows::load(pool, &need3, domain_root, now).await?
        };
        let saved_media: Option<(String, Option<String>, Option<i64>)> = rows2
            .submissions
            .get_mut(&res.primary_sub_id)
            .and_then(|s| {
                let mid = s
                    .media_comment_id
                    .take()
                    .filter(|m| !m.trim().is_empty())?;
                let mtype = s.media_comment_type.clone();
                let att_id = s.attachment_id;
                Some((mid, mtype, att_id))
            });
        // The body was rendered once before the write (`submission_body_json`), so
        // render it outside `full_submission_json`, which can't run the async resolver.
        let saved_body: Option<String> = if !rows2.has_brand_overrides {
            rows2
                .submissions
                .get_mut(&res.primary_sub_id)
                .and_then(|s| s.body.take())
        } else {
            None
        };
        let (mut gs2, cw2) = rows2.policy_scopes(Some(viewer), domain_root);
        gs2.accounts.push(AccountId(domain_root));
        let fscope = extras.files_scope(Some(viewer), domain_root);
        let mut perm2 = SubPerm::load(&call, &gs2, &cw2, Some(&fscope)).await.map_err(Fallback::after_write)?;
        let (mut obj, file_assoc_access, media_att_json) = perm2
            .ask(|p| {
                let v = view(&call, p, &rows2.base);
                let av = AssignmentView {
                    view: &v,
                    rows: &rows2,
                    encryption_key: &ek,
                    jwt_key: jk,
                };
                let (main, _) = full_submission_json(
                    &av,
                    &extras,
                    &SubmissionArgs {
                        submission: res.primary_sub_id,
                        assignment: asg.id,
                        includes: &includes,
                        response_fields: None,
                        exclude_response_fields: &[],
                        anonymize_user_id: false,
                    },
                )?;
                let faa = p.feature_enabled(AccountId(domain_root), "file_association_access");
                let media_att = if let Some((_, _, Some(att_id))) = saved_media.as_ref() {
                    if !main.contains_key("attachments")
                        && extras.attachment_rows.attachments.contains_key(att_id)
                    {
                        let loc = format!("submission_{}", res.primary_sub_id);
                        let url_opts = canvas_serializers::attachment::AttachmentUrlOpts {
                            location: Some(&loc),
                            ..canvas_serializers::attachment::AttachmentUrlOpts::default()
                        };
                        let att_opts = canvas_serializers::attachment::AttachmentOpts {
                            includes: &[],
                            skip_permission_checks: true,
                            ..canvas_serializers::attachment::AttachmentOpts::default()
                        };
                        let mut aj = canvas_serializers::attachment::attachment_json(
                            av.view.p,
                            &extras.attachment_rows,
                            av.view.viewer,
                            av.view.domain_root,
                            av.view.origin,
                            *att_id,
                            &url_opts,
                            &att_opts,
                        )?;
                        aj.insert("preview_url".into(), Value::Null);
                        Some(Value::Object(aj))
                    } else {
                        None
                    }
                } else {
                    None
                };
                Ok::<_, canvas_serializers::Unported>((main, faa, media_att))
            })
            .await??;
        if let Some(b) = saved_body {
            let b = if b.trim().is_empty() {
                b
            } else {
                submission_body_json(&call, ctx.course.id, viewer, &b, res.primary_sub_id).await.map_err(Fallback::after_write)?
            };
            obj.insert("body".into(), Value::String(b));
        }
        if let Some(aj) = media_att_json {
            obj.insert("attachments".into(), Value::Array(vec![aj]));
        }
        if let Some((mid, mtype, _)) = saved_media {
            let loc = file_assoc_access.then(|| format!("submission_{}", res.primary_sub_id));
            obj.insert(
                "media_comment".into(),
                build_media_comment_json(
                    &call.origin,
                    viewer,
                    &mid,
                    mtype.as_deref(),
                    None,
                    loc.as_deref(),
                ),
            );
        }

        let mut resp = call.enc.render(StatusCode::CREATED, Value::Object(obj));
        let loc = format!(
            "{}/api/v1/courses/{}/assignments/{}/submissions/{}",
            call.origin, ctx.course.id, asg.id, viewer
        );
        if let Ok(hv) = axum::http::HeaderValue::from_str(&loc) {
            resp.headers_mut().insert(axum::http::header::LOCATION, hv);
        }
        return Ok(resp);
    }

    // Web JSON (`@submission.as_json(include: :submission_comments, methods: :late)`)
    use crate::routes::speedgrader::common as sgc;
    use canvas_db::speedgrader_rows as sgdb;
    let sub = sgdb::find_submission_by_id(pool, res.primary_sub_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let all_comments = sgdb::all_comments_for_submissions(pool, &[sub.id]).await?;
    let mut obj = crate::routes::speedgrader::submission_attrs_map(&sub);
    obj.insert("late".into(), json!(res.primary_late));
    let comments_arr: Vec<Value> = all_comments
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "submission_id": c.submission_id,
                "author_id": c.author_id,
                "author_name": c.author_name,
                "comment": c.comment,
                "created_at": sgc::opt_time(c.created_at),
                "updated_at": sgc::opt_time(c.updated_at),
                "context_id": ctx.course.id,
                "context_type": "Course",
                "hidden": c.hidden,
                "attachment_ids": c.attachment_ids,
                "media_comment_id": c.media_comment_id,
                "media_comment_type": c.media_comment_type,
                "group_comment_id": c.group_comment_id,
                "assessment_request_id": c.assessment_request_id,
                "anonymous": c.anonymous,
                "root_account_id": c.root_account_id,
                "provisional_grade_id": c.provisional_grade_id,
                "edited_at": sgc::opt_time(c.edited_at),
                "draft": c.draft,
                "attempt": c.attempt,
                "workflow_state": "active",
            })
        })
        .collect();
    obj.insert("submission_comments".into(), Value::Array(comments_arr));
    let mut resp = call.enc.render(StatusCode::CREATED, json!({ "submission": obj }));
    let loc = format!("{}/courses/{}/gradebook", call.origin, ctx.course.id);
    if let Ok(hv) = axum::http::HeaderValue::from_str(&loc) {
        resp.headers_mut().insert(axum::http::header::LOCATION, hv);
    }
    Ok(resp)
}

// ---------------------------------------------------------------------------
// 3. `submissions#update` (web)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn web_update_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_user: String,
    lang: Option<String>,
    wants_json: bool,
    upload: Option<crate::file_store::UploadedFile>,
    text: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    english_context(&call, &ctx.course).await?;

    let asg_id = parse_local_id(&raw_asg)?;
    let pool = call.ctx.app.db.default_pool();
    if sdb::find_active_assignment(pool, ctx.course.id, asg_id, true)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let uid = parse_local_id(&raw_user)?;
    web_comment(call, ctx.course.id, asg_id, uid, wants_json, upload, text).await
}

/// `submissions#update` (web) for SpeedGrader's plain-text comment by a
/// grader: `Assignment#update_submission` -> `Submission#add_comment`, then
/// the legacy `Submission#as_json` list. Anything else goes to Rails.
async fn web_comment(
    call: Call,
    course_id: i64,
    asg_id: i64,
    uid: i64,
    wants_json: bool,
    upload: Option<crate::file_store::UploadedFile>,
    text: bool,
) -> Outcome {
    use crate::routes::speedgrader::common as sgc;
    use canvas_db::speedgrader_rows as sgdb;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let sp_empty = indexmap::IndexMap::new();
    let sp = match call.params.value("submission") {
        Some(Param::Hash(m)) => m,
        _ => &sp_empty,
    };
    let req_provisional = param_bool(sp.get("provisional"));
    let req_final = param_bool(sp.get("final"));
    let draft = param_bool(sp.get("draft_comment"));
    let is_group_comment = param_bool(sp.get("group_comment"));
    let media_comment_id = sp
        .get("media_comment_id")
        .and_then(Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let media_comment_type = sp
        .get("media_comment_type")
        .and_then(Param::text)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_comment = sp.get("comment").and_then(Param::text).unwrap_or("").trim();
    let mut comment = if raw_comment.contains('<') {
        crate::user_content::sanitize(raw_comment)?
    } else {
        raw_comment.to_string()
    };
    if comment.is_empty() && upload.is_some() {
        comment = "Please see attached files.".to_string();
    }
    let has_comment_content = !comment.is_empty() || upload.is_some() || media_comment_id.is_some();
    let file = match upload {
        Some(f) => Some(plan_comment_file(&call, f)?),
        None => None,
    };
    // `@context.all_students.find(params[:id])`
    if sdb::find_course_student_user(pool, course_id, uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let Some(asg) = sdb::find_active_assignment(pool, course_id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let provisional = asg.moderated_grading && req_provisional;
    let Some(sga) = sgdb::assignment_by_id(pool, asg.id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(course) = sgdb::course_by_id(pool, course_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let instructors = if viewer == uid {
        comment_instructors(&call, course_id, viewer).await?
    } else {
        Vec::new()
    };
    // Rails' `find_or_create_submission` runs before authorization.
    let sub_id =
        sdb::find_or_create_submission_minimal(pool, course_id, asg.id, uid, asg.root_account_id, now)
            .await?;
    let Some(sub) = sgdb::find_submission_by_id(pool, sub_id).await? else {
        return Err(Fallback::AFTER_WRITE);
    };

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
    let (can_comment, _read_grades, _can_read, _admin, acct_admin, post_manually) = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView { view: &v, rows: &rows, encryption_key: &ek, jwt_key: jk };
            let me = Some(UserId(viewer));
            let sf = &p.facts.coursework.submissions[&sub_id];
            let c = &p.facts.courses[&CourseId(course_id)];
            (
                p.grants(sf, me, "comment"),
                p.grants(c, me, "view_all_grades")
                    || (asg_row.workflow_state == "published" && p.grants(c, me, "manage_grades")),
                p.grants(sf, me, "read"),
                p.grants(c, me, "manage_grades") || p.grants(c, me, "read_as_admin"),
                sgc::course_account_membership_allows(p, c, UserId(viewer), None),
                assignment_post_manually(&av, asg_row),
            )
        })
        .await?;
    if !can_comment {
        return Ok(unauthorized(&call));
    }

    let scope = GroupScope {
        users: vec![UserId(viewer)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut sgperm = sgc::SgPerm::load(&call, &scope).await?;
    let is_final = if provisional && req_final {
        sgperm
            .ask(|p| sgc::permits_moderation(p, &sga, viewer))
            .await?
    } else {
        false
    };

    // Validate `attempt` BEFORE any DB writes!
    let a2_student = sgperm.course_flag(course_id, "assignments_2_student").await?;
    let attempt = if a2_student {
        match sp.get("attempt").and_then(Param::text) {
            None => None,
            Some(t) => match t.trim().parse::<i32>() {
                Ok(n) if n >= 0 && n <= sub.attempt.unwrap_or(0) => Some(n),
                _ => {
                    return Ok(call.error(ApiError::Json(
                        StatusCode::BAD_REQUEST,
                        json!({ "errors": { "attempt": ["is invalid"] } }),
                    )));
                }
            },
        }
    } else if sub.workflow_state == "unsubmitted" {
        None
    } else {
        sub.attempt
    };

    let mut hidden = if provisional {
        false
    } else if post_manually {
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
    let is_instructor = acct_admin || sg::is_course_instructor(pool, course_id, viewer).await?;
    if has_comment_content && !provisional && sub.posted_at.is_none() && !post_manually && !draft && is_instructor {
        hidden = false;
        if let Err(e) = crate::routes::modules::module_action::with_module_actions(
            &call.ctx,
            sg::post_submission_for_comment(pool, asg.id, course_id, sub_id, now),
        )
        .await?
        {
            return grade_error_to_outcome(&call, e).map_err(Fallback::after_write);
        }
    }

    let provisional_grade = if provisional {
        // write-safety-reset: the post above runs only when not `provisional`
        let pg = match ensure_provisional_grade(
            pool,
            &sga,
            course_id,
            sub_id,
            viewer,
            is_final,
            None,
            now,
        )
        .await
        {
            Ok(pg) => pg,
            // write-safety: the call's own error, before it writes; nothing earlier on this path wrote
            Err(e) => return grade_error_to_outcome(&call, e),
        };
        Some(pg)
    } else {
        None
    };

    // `@assignment.attachments.new(...)`, stored and saved before the comment
    let file_id = match file {
        Some(f) => Some(
            store_comment_file(&call, f, asg.id, viewer, now)
                .await
                .map_err(|f| if provisional { Fallback::after_write(f) } else { f })?,
        ),
        None => None,
    };

    let mut response_sub_ids: Vec<i64> = vec![sub_id];
    if has_comment_content {
        let author_name = sdb::find_active_user_short_name(pool, viewer).await?;
        let (comment_group_id, target_subs): (Option<String>, Vec<(i64, i64, Option<String>)>) =
            if is_group_comment && !provisional && asg.group_category_id.is_some() {
                let (gid, members) =
                    sg::group_students(pool, course_id, asg.group_category_id, uid).await?;
                let uuid = gid.map(|_| sg::generate_uuid_v4());
                let mut v = Vec::with_capacity(members.len());
                for m_uid in members {
                    let s = sg::find_or_create_submission_full(
                        pool,
                        course_id,
                        asg.id,
                        m_uid,
                        asg.root_account_id,
                        now,
                    )
                    .await?;
                    v.push((s.id, s.user_id, s.anonymous_id));
                }
                (uuid, v)
            } else {
                (None, vec![(sub_id, uid, sub.anonymous_id.clone())])
            };

        if target_subs.len() > 1 {
            let visible_ids: Vec<i64> = target_subs
                .iter()
                .filter(|(_, t_uid, _)| is_instructor || *t_uid == viewer)
                .map(|(t_sub_id, _, _)| *t_sub_id)
                .collect();
            if !visible_ids.is_empty() {
                response_sub_ids = visible_ids;
            }
        }

        let cached_yaml = if let Some(fid) = file_id {
            canvas_db::submission_comment_files::attributes_yaml(pool, &[fid])
                .await?
        } else {
            None
        };

        for (t_sub_id, t_uid, t_anon_id) in target_subs {
            let comment_id = sdb::insert_submission_comment(
                pool, t_sub_id, course_id, asg.root_account_id, viewer, author_name.as_deref(),
                &comment, hidden, asg.anonymous_peer_reviews, now,
            )
            .await?;
            if let Some(ref gcid) = comment_group_id {
                sg::set_submission_comment_group_id(pool, comment_id, gcid).await?;
            }
            if let (Some(fid), Some(ref cached)) = (file_id, cached_yaml.as_ref()) {
                canvas_db::submission_comment_files::attach(pool, comment_id, &[fid], cached).await?;
            }
            if attempt.is_some() {
                sdb::set_submission_comment_attempt(pool, comment_id, attempt).await?;
            }
            if draft {
                sdb::set_submission_comment_draft(pool, comment_id).await?;
            }
            if media_comment_id.is_some() || provisional_grade.is_some() {
                sg::update_submission_comment_extras(
                    pool,
                    comment_id,
                    None,
                    media_comment_id,
                    media_comment_type,
                    provisional_grade.as_ref().map(|pg| pg.id),
                )
                .await?;
            }
            if let Some(ref pg) = provisional_grade {
                sgdb::touch_submissions(pool, &[t_sub_id], now).await?;
                let payload = json!({
                    "submission_comment_id": comment_id,
                    "provisional_grade_id": pg.id,
                })
                .to_string();
                let _ = sgdb::create_moderation_event(
                    pool,
                    asg.id,
                    Some(t_sub_id),
                    viewer,
                    "submission_comment_created",
                    &payload,
                    now,
                )
                .await;
            } else {
                let recipients: &[i64] = if viewer == t_uid {
                    &instructors
                } else {
                    std::slice::from_ref(&t_uid)
                };
                canvas_db::submission_callbacks::send_comment_to_stream_recipients(pool, t_sub_id, recipients, now)
                    .await
                    .map_err(Fallback::after_write)?;
                if !hidden {
                    sdb::refresh_submission_comments_count(pool, t_sub_id).await?;
                }
                if !draft {
                    if viewer != t_uid {
                        sdb::participate_submission(
                            pool, t_sub_id, course_id, t_uid, asg.root_account_id, "comment", "unread",
                            if post_manually { sub.posted_at.is_some() } else { true }, now,
                        )
                        .await?;
                    }
                    let notif_users = sgdb::users_by_ids(pool, &[viewer, t_uid])
                        .await
                        .unwrap_or_default();
                    let author_u = notif_users.iter().find(|u| u.id == viewer);
                    let student_u = notif_users.iter().find(|u| u.id == t_uid);
                    let author_full = author_u
                        .and_then(|u| u.name.as_deref())
                        .or(author_name.as_deref())
                        .unwrap_or("");
                    let author_short = author_u
                        .and_then(|u| u.short_name.as_deref())
                        .or(author_name.as_deref())
                        .unwrap_or("");
                    let student_short = student_u
                        .and_then(|u| u.short_name.as_deref())
                        .or_else(|| student_u.and_then(|u| u.name.as_deref()))
                        .unwrap_or("");
                    let _ = crate::notifications::send_submission_comment_notifications(
                        &call.ctx.app,
                        call.ctx.domain_root_account.id,
                        &call.origin,
                        &crate::notifications::SubmissionCommentNotif {
                            comment_id,
                            submission_id: t_sub_id,
                            assignment_id: asg.id,
                            assignment_title: sga.title.as_deref().unwrap_or(""),
                            course_id,
                            course_name: course.name.as_deref().unwrap_or(""),
                            course_code: course.course_code.as_deref().unwrap_or(""),
                            root_account_id: asg.root_account_id,
                            student_id: t_uid,
                            student_short_name: student_short,
                            anonymous_id: t_anon_id.as_deref(),
                            author_id: viewer,
                            author_name: author_full,
                            author_short_name: author_short,
                            author_email: "",
                            author_is_instructor: is_instructor,
                            author_anonymous_id: None,
                            anonymize_students: asg.anonymous_grading.unwrap_or(false),
                            anonymize_author: asg.anonymous_peer_reviews,
                            comment_text: &comment,
                            media_comment: media_comment_id.is_some(),
                            assignment_published: asg.workflow_state == "published",
                            course_available: course.workflow_state == "available",
                            comments_posted: !hidden,
                            student_can_read_course: true,
                        },
                        now,
                    )
                    .await;
                }
            }
        }
    }

    if !(wants_json || text) {
        let loc = format!(
            "{}/courses/{course_id}/assignments/{}/submissions/{uid}",
            call.origin, asg.id
        );
        return Ok(crate::redirect::found(&loc));
    }

    // Response: `@submissions.map { |s| s.as_json(json_args) }` plus comments.
    let mut response_subs = Vec::with_capacity(response_sub_ids.len());
    for &r_id in &response_sub_ids {
        let s = sgdb::find_submission_by_id(pool, r_id).await?.ok_or(Fallback::AFTER_WRITE)?;
        response_subs.push(s);
    }
    let all_comments = sgdb::all_comments_for_submissions(pool, &response_sub_ids).await?;
    let anon_students = sgc::anonymize_students(pool, &sga).await?;
    let avatars = sgc::account_service_enabled(pool, course.account_id, "avatars").await?;
    let mut user_ids = vec![viewer, uid];
    user_ids.extend(response_subs.iter().map(|s| s.user_id));
    user_ids.extend(all_comments.iter().filter_map(|c| c.author_id));
    let users_by_id =
        sgc::map_by_id(sgdb::users_by_ids(pool, &sgc::unique_i64s(user_ids)).await?, |u| u.id);
    let student_anon: HashMap<i64, Option<String>> =
        response_subs.iter().map(|s| (s.user_id, s.anonymous_id.clone())).collect();
    let grader_anon: HashMap<i64, String> = if provisional {
        sgdb::moderation_graders_for_assignment(pool, asg.id)
            .await?
            .into_iter()
            .map(|g| (g.user_id, g.anonymous_id))
            .collect()
    } else {
        HashMap::new()
    };
    let use_body_wc = sgperm.site_admin_flag("use_body_word_count").await?;
    let mut submissions_out = Vec::with_capacity(response_subs.len());
    for rsub in &response_subs {
        let rsub_comments: Vec<_> =
            all_comments.iter().filter(|c| c.submission_id == Some(rsub.id)).cloned().collect();
        let comments_json = sgperm
            .ask(|p| {
                let visible = sgc::filter_visible_comments(p, &sga, rsub, &rsub_comments, viewer);
                sgc::anonymous_moderated_submission_comments_json(
                    p, &sga, &visible, viewer, avatars, anon_students, &ek, &student_anon,
                    &grader_anon, &users_by_id,
                )
            })
            .await?;
        let mut obj = crate::routes::speedgrader::submission_attrs_map(rsub);
        // methods in `json_serialization_full_parameters` order: attachments, entered_score,
        // entered_grade, word_count
        obj.insert("attachments".into(), json!([]));
        if let Some(ref pg) = provisional_grade {
            let matches_current = match (rsub.submitted_at, pg.graded_at) {
                (None, _) | (_, None) => true,
                (Some(sub_at), Some(gr_at)) => sub_at <= gr_at,
            };
            obj.insert("grade".into(), json!(pg.grade));
            obj.insert("score".into(), pg.score.map_or(Value::Null, sgc::json_f64));
            obj.insert("graded_at".into(), sgc::opt_time(pg.graded_at));
            obj.insert("grade_matches_current_submission".into(), json!(matches_current));
            obj.insert("entered_score".into(), pg.score.map_or(Value::Null, sgc::json_f64));
            obj.insert("entered_grade".into(), json!(pg.grade));
        } else {
            let entered_score = match (rsub.score, rsub.points_deducted) {
                (Some(s), Some(d)) => Some(s + d),
                (s, _) => s,
            };
            let entered_grade = if rsub.points_deducted.is_some_and(|d| d > 0.0) {
                entered_score.map(crate::routes::speedgrader::format_points_grade)
            } else {
                rsub.grade.clone()
            };
            obj.insert("entered_score".into(), entered_score.map_or(Value::Null, sgc::json_f64));
            obj.insert("entered_grade".into(), json!(entered_grade));
        }
        obj.insert(
            "word_count".into(),
            json!(crate::routes::speedgrader::submission_word_count(rsub, use_body_wc)),
        );
        if provisional {
            obj.insert(
                "provisional_grade_id".into(),
                json!(provisional_grade.as_ref().map(|pg| pg.id)),
            );
        }
        obj.insert("submission_comments".into(), Value::Array(comments_json));
        submissions_out.push(json!({ "submission": obj }));
    }
    let mut res = call.enc.render(StatusCode::CREATED, Value::Array(submissions_out));
    if text {
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
        );
    }
    let location = format!("{}/courses/{course_id}/gradebook", call.origin);
    if let Ok(hv) = axum::http::HeaderValue::from_str(&location) {
        res.headers_mut().insert(axum::http::header::LOCATION, hv);
    }
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res.headers_mut().insert(
        axum::http::header::PRAGMA,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    Ok(res)
}

/// A comment file Rails stores as given (`Attachments::Storage.store_for_attachment`).
struct CommentFile {
    file: crate::file_store::UploadedFile,
    store: crate::file_store::LocalStore,
    filename: String,
    display_name: String,
    content_type: String,
}

fn plan_comment_file(call: &Call, file: crate::file_store::UploadedFile) -> Result<CommentFile, Fallback> {
    use crate::file_store;
    let original = file.filename.clone().unwrap_or_default();
    let mut filename: String = original
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') { c } else { '_' })
        .collect();
    let display_name = file_store::truncate_filename(&original, 255);
    let content_type = match file.content_type.as_deref().map(str::trim) {
        Some(ct) if !ct.is_empty() && ct != "application/octet-stream" => ct.to_string(),
        _ => file_store::mimetype(&original).to_string(),
    };
    let mut pieces: Vec<&str> = filename.split('.').collect();
    while pieces.last() == Some(&"") {
        pieces.pop();
    }
    if pieces.len() < 2 {
        if let Some(ext) = file_store::extension_for_mime(&content_type) {
            if !filename.is_empty() {
                filename.push('.');
                filename.push_str(ext);
            }
        }
    }
    if filename.is_empty() {
        filename = "file".to_string();
    }
    let store = file_store::LocalStore::from_env(call.ctx.app.test_mode)?;
    Ok(CommentFile { file, store, filename, display_name, content_type })
}

/// The assignment's attachment: linked to a root with the same md5 in the
/// root account's namespace, else written to the store (with `infer_encoding`
/// queued for text).
async fn store_comment_file(
    call: &Call,
    f: CommentFile,
    assignment_id: i64,
    me: i64,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    use canvas_db::submission_comment_files as scf;
    let pool = call.ctx.app.db.default_pool();
    let root_account = call.ctx.domain_root_account.id;
    let namespace = format!("account_{root_account}");
    let md5 = crate::file_store::md5_hex(&f.file.bytes);
    let mut root = None;
    for (id, filename) in canvas_db::discussions_uploads::md5_root_candidates(pool, &md5, &namespace, &f.content_type).await? {
        if f.store.exists(id, &filename) {
            root = Some((id, filename));
            break;
        }
    }
    let uuid = crate::file_store::generate_uuid();
    let id = scf::insert(
        pool,
        &scf::NewCommentFile {
            assignment_id,
            root_account_id: root_account,
            user_id: me,
            filename: root.as_ref().map_or(f.filename.as_str(), |(_, n)| n.as_str()),
            display_name: &f.display_name,
            content_type: &f.content_type,
            uuid: &uuid,
            namespace: &namespace,
            size: f.file.bytes.len() as i64,
            md5: &md5,
            root_attachment_id: root.as_ref().map(|(id, _)| *id),
            now,
        },
    )
    .await?;
    if root.is_none() {
        f.store
            .write(id, &f.filename, &f.file.bytes)
            .map_err(|_| Fallback::AFTER_WRITE)?;
        if f.content_type.contains("text") {
            let default_shard_id = canvas_db::default_shard_id(pool).await?;
            let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                canvas_jobs::ruby::PerformableMethod::on_record("Attachment", id, "infer_encoding")
                    .sender(canvas_jobs::ruby::Sender::SelfObject),
            );
            let opts = canvas_jobs::ruby::RubyOptions {
                shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
                ..canvas_jobs::ruby::RubyOptions::default()
            };
            let mut conn = pool.acquire().await?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }
    Ok(id)
}
