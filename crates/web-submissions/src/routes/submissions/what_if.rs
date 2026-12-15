//! `WhatIfGradesApiController` (`app/controllers/what_if_grades_api_controller.rb`):
//! - `PUT /api/v1/submissions/:id/what_if_grades` (`#update`)
//! - `PUT /api/v1/courses/:course_id/what_if_grades/reset` (`#reset_for_student_course`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::grade_calculator::{
    self as gc, ComputeScoresOptions, ComputedGroupSum, ComputedTotal, UserComputedGrades,
};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use serde_json::{Map, Value, json};

use super::super::courses::{find_course, require_user, unauthorized};
use super::{SubPerm, parse_local_id};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

type Outcome = Result<Response, Fallback>;

/// `PUT /api/v1/submissions/{id}/what_if_grades` (and `.json`).
pub async fn update(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| update_action(call, raw_id)).await
}

/// `PUT /api/v1/courses/{course_id}/what_if_grades/reset` (and `.json`).
pub async fn reset_for_student_course(
    State(app): State<AppState>,
    Path(raw_course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| reset_action(call, raw_course_id)).await
}

/// `WhatIfGradesApiController#validate_student_entered_score` +
/// `SubmissionsHelper#sanitize_student_entered_score`.
/// Returns `None` when validation fails (400 Bad Request), else `Some(sanitized)`.
fn parse_student_entered_score(param: &Param) -> Option<Option<f64>> {
    match param {
        Param::Null => Some(None),
        Param::Str(s) if s == "null" => Some(None),
        // `validate_student_entered_score` accepts "nil", then
        // `sanitize_student_entered_score` does `"nil".to_f.round(2) == 0.0`.
        Param::Str(s) if s == "nil" => Some(Some(0.0)),
        Param::Num(s) => {
            let v = parse_ruby_float(s)?;
            Some(Some(gc::ruby_round(v, 2)))
        }
        Param::Str(s) => {
            let v = parse_ruby_float(s)?;
            Some(Some(gc::ruby_round(v, 2)))
        }
        Param::Bool(_) | Param::List(_) | Param::Hash(_) => None,
    }
}

/// Ruby `Kernel#Float(str)`: trims ASCII whitespace, accepts decimal/scientific
/// floats (and underscores between digits), rejects empty/NaN/Infinity/junk.
fn parse_ruby_float(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let clean: String = if s.contains('_') {
        // Reject leading/trailing/adjacent underscores like Ruby `Float()`
        let bytes = s.as_bytes();
        if bytes[0] == b'_' || bytes[bytes.len() - 1] == b'_' {
            return None;
        }
        let mut out = String::with_capacity(s.len());
        let mut prev_us = false;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'_' {
                if prev_us
                    || !bytes[i - 1].is_ascii_digit()
                    || !bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                {
                    return None;
                }
                prev_us = true;
            } else {
                prev_us = false;
                out.push(b as char);
            }
        }
        out
    } else {
        s.to_string()
    };
    let v = clean.parse::<f64>().ok()?;
    if v.is_finite() { Some(v) } else { None }
}

fn json_f64(v: f64) -> Value {
    if v.is_finite() { json!(v) } else { Value::Null }
}

fn json_opt_f64(v: Option<f64>) -> Value {
    match v {
        Some(x) if x.is_finite() => json!(x),
        _ => Value::Null,
    }
}

fn total_to_json(t: &ComputedTotal) -> Value {
    let mut m = Map::new();
    m.insert("grade".into(), json_opt_f64(t.grade));
    m.insert("total".into(), json_opt_f64(t.total));
    if let Some(p) = t.possible {
        m.insert("possible".into(), json_f64(p));
    }
    if let Some(ref d) = t.dropped {
        m.insert("dropped".into(), json!(d));
    }
    Value::Object(m)
}

fn groups_to_json(groups: &[ComputedGroupSum], default_shard: i64) -> Value {
    let mut m = Map::new();
    for g in groups {
        let global_id = default_shard * canvas_core::id::IDS_PER_SHARD + g.id;
        let mut gm = Map::new();
        gm.insert("id".into(), json!(g.id));
        gm.insert("global_id".into(), json!(global_id));
        if g.kept_empty {
            gm.insert("score".into(), json!(0.0_f64));
            gm.insert("possible".into(), json!(0.0_f64));
        } else {
            gm.insert("score".into(), json_f64(g.score_decimal.parse::<f64>().unwrap_or(0.0)));
            gm.insert(
                "possible".into(),
                json_f64(g.possible_decimal.parse::<f64>().unwrap_or(0.0)),
            );
        }
        gm.insert("weight".into(), json_opt_f64(g.weight));
        gm.insert("grade".into(), json_opt_f64(g.grade));
        gm.insert("dropped".into(), json!(g.dropped));
        m.insert(g.id.to_string(), Value::Object(gm));
    }
    Value::Object(m)
}

fn grades_to_json(grades: &[UserComputedGrades], default_shard: i64) -> Value {
    Value::Array(
        grades
            .iter()
            .map(|g| {
                let mut m = Map::new();
                m.insert("current".into(), total_to_json(&g.current));
                m.insert("current_groups".into(), groups_to_json(&g.current_groups, default_shard));
                m.insert("final".into(), total_to_json(&g.r#final));
                m.insert("final_groups".into(), groups_to_json(&g.final_groups, default_shard));
                Value::Object(m)
            })
            .collect(),
    )
}

async fn update_action(call: Call, raw_id: String) -> Outcome {
    let raw_id = api::format::api_segment(&raw_id)?;
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();

    let sub_id = parse_local_id(raw_id)?;
    // `@current_user.submissions.find(params[:id])` (`active` scope: workflow_state <> 'deleted')
    let row = gc::what_if_submission_lookup(pool, sub_id, viewer)
        .await
        .map_err(canvas_db::Error::from)?;

    let Some((id, course_id, asg_state)) = row else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `submission.grants_right?(@current_user, :submit)`:
    // since `s.user_id == viewer`, the only rule granting `:submit` is `assignment.published?`.
    if asg_state != "published" {
        return Ok(unauthorized(&call));
    }

    let what_if_grade = match call.params.value("student_entered_score").and_then(parse_student_entered_score) {
        Some(v) => v,
        None => {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "student_entered_score is required to be either a number or null." }),
            )));
        }
    };

    let course_root = gc::course_root_account_id(pool, course_id)
        .await
        .map_err(canvas_db::Error::from)?;
    let root_account_id = course_root.unwrap_or(call.ctx.domain_root_account.id);

    let perm = SubPerm::load(&call, &GroupScope::default(), &CourseworkScope::default(), None).await?;
    let ignore_unposted_anonymous = perm
        .account_feature_enabled(root_account_id, "grade_calc_ignore_unposted_anonymous")
        .await?;
    let deprioritize_nonactive = perm
        .account_feature_enabled(root_account_id, "deprioritize_nonactive_section_overrides")
        .await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;

    // `submission.update_column(:student_entered_score, what_if_grade)` — no `updated_at` touch!
    gc::set_student_entered_score(pool, id, what_if_grade)
        .await
        .map_err(canvas_db::Error::from)
        .map_err(Fallback::after_write)?;

    let grades = gc::compute_scores(
        pool,
        &[viewer],
        course_id,
        now,
        ComputeScoresOptions {
            use_what_if_scores: true,
            ignore_unposted_anonymous,
            deprioritize_nonactive_section_overrides: deprioritize_nonactive,
        },
    )
    .await
    .map_err(canvas_db::Error::from)
    .map_err(Fallback::after_write)?;

    let mut sub_obj = Map::new();
    sub_obj.insert("id".into(), json!(id));
    sub_obj.insert("student_entered_score".into(), json_opt_f64(what_if_grade));

    let mut body = Map::new();
    body.insert("grades".into(), grades_to_json(&grades, default_shard));
    body.insert("submission".into(), Value::Object(sub_obj));
    Ok(call.json(Value::Object(body)))
}

async fn reset_action(call: Call, raw_course_id: String) -> Outcome {
    let raw_course_id = api::format::api_segment(&raw_course_id)?;
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let course = match find_course(&call, raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    // `@domain_root_account.all_courses.active.find(params[:course_id])`
    if course.root_account_id != domain_root {
        return Ok(call.error(ApiError::NotFound));
    }

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let can_reset = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, Some(UserId(viewer)), "reset_what_if_grades"))
        })
        .await?;
    if !can_reset {
        return Ok(unauthorized(&call));
    }

    let ignore_unposted_anonymous = perm
        .account_feature_enabled(course.root_account_id, "grade_calc_ignore_unposted_anonymous")
        .await?;
    let deprioritize_nonactive = perm
        .account_feature_enabled(course.root_account_id, "deprioritize_nonactive_section_overrides")
        .await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;

    // `Submission.where(user: @current_user, course:).update_all(student_entered_score: nil, updated_at: Time.zone.now)`
    gc::reset_student_entered_scores(pool, viewer, course.id, now)
        .await
        .map_err(canvas_db::Error::from)
        .map_err(Fallback::after_write)?;

    let grades = gc::compute_scores(
        pool,
        &[viewer],
        course.id,
        now,
        ComputeScoresOptions {
            use_what_if_scores: false,
            ignore_unposted_anonymous,
            deprioritize_nonactive_section_overrides: deprioritize_nonactive,
        },
    )
    .await
    .map_err(canvas_db::Error::from)
    .map_err(Fallback::after_write)?;

    Ok(call.json(json!({ "grades": grades_to_json(&grades, default_shard) })))
}
