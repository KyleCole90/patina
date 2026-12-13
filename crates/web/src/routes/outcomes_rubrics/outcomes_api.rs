//! `OutcomesApiController` (`app/controllers/outcomes_api_controller.rb`).
//! - `GET /api/v1/outcomes/{id}`
//! - `PUT /api/v1/outcomes/{id}`
//! - `GET /api/v1/courses/{course_id}/outcome_alignments`

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::outcomes_rubrics_rows::{self as db, LearningOutcomeRow};
use canvas_db::outcomes_rubrics_writes::{self as writes, UpdateOutcome};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, OutcomeCriterion, OutcomeJsonOpts, OutcomeRating, Perm, ScopeKind, can_edit_outcome, check_outcome_owner,
    load_context, outcome_json, parse_id, reject, scope_for_context, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub async fn show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| show_action(call, id)).await
}

pub async fn update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| update_action(call, id)).await
}

pub async fn outcome_alignments(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| alignments_action(call, course_id)).await
}

fn scope_for_outcome(outcome: &LearningOutcomeRow, user: Option<UserId>) -> (GroupScope, OutcomesRubricsScope) {
    let mut gs = GroupScope::default();
    if let Some(u) = user {
        gs.users.push(u);
    }
    match (outcome.context_type.as_deref(), outcome.context_id) {
        (Some("Account"), Some(id)) => gs.accounts.push(AccountId(id)),
        (Some("Course"), Some(id)) => gs.courses.push(CourseId(id)),
        _ => {}
    }
    let ors = OutcomesRubricsScope {
        learning_outcomes: vec![outcome.id],
        ..Default::default()
    };
    (gs, ors)
}

async fn render_single_outcome(
    call: &Call,
    perm: &mut Perm<'_>,
    outcome: &LearningOutcomeRow,
    me: Option<UserId>,
) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let can_edit = can_edit_outcome(perm, outcome, me).await?;
    let updateable = db::updateable_rubrics_outcome_ids(pool, &[outcome.id]).await?;
    let assessed_set = db::assessed_outcome_ids(pool, &[outcome.id], None).await?;
    let mastery_scales_enabled = perm
        .account_feature_enabled(
            call.ctx.domain_root_account.id,
            "account_level_mastery_scales",
        )
        .await?;
    let add_defaults = call.params.get("add_defaults") == Some("true");
    let empty_fd = HashMap::new();
    let opts = OutcomeJsonOpts {
        abbrev: false,
        add_defaults,
        mastery_scales_enabled,
        scale_opts: None,
        assessed_outcomes: None,
        updateable_rubrics: &updateable,
        friendly_descriptions: &empty_fd,
        rating_percents: None,
    };
    let obj = outcome_json(outcome, can_edit, assessed_set.contains(&outcome.id), &opts)?;
    Ok(call.json(Value::Object(obj)))
}

async fn show_action(call: Call, raw_id: String) -> Outcome {
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(outcome) = db::find_active_outcome(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let (gs, ors) = scope_for_outcome(&outcome, me);
    let mut perm = Perm::load(&call, gs, &ors).await?;
    check_outcome_owner(&perm, &outcome)?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.outcomes_rubrics.learning_outcomes[&id], me, "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    render_single_outcome(&call, &mut perm, &outcome, me).await
}

pub const CALCULATION_METHODS: &[&str] = &[
    "decaying_average",
    "weighted_average",
    "standard_decaying_average",
    "n_mastery",
    "highest",
    "latest",
    "average",
];

pub fn valid_calculation_int(method: &str, int: Option<i16>) -> Result<(), String> {
    match method {
        "decaying_average" | "weighted_average" => match int {
            Some(v) if (1..=99).contains(&v) => Ok(()),
            _ => Err(format!(
                "'{}' is not a valid value for this calculation method. The value must be between '1' and '99'",
                int.map(|v| v.to_string()).unwrap_or_default()
            )),
        },
        "standard_decaying_average" => match int {
            Some(v) if (50..=99).contains(&v) => Ok(()),
            _ => Err(format!(
                "'{}' is not a valid value for this calculation method. The value must be between '50' and '99'",
                int.map(|v| v.to_string()).unwrap_or_default()
            )),
        },
        "n_mastery" => match int {
            Some(v) if (1..=10).contains(&v) => Ok(()),
            _ => Err(format!(
                "'{}' is not a valid value for this calculation method. The value must be between '1' and '10'",
                int.map(|v| v.to_string()).unwrap_or_default()
            )),
        },
        "highest" | "latest" | "average" => {
            if int.is_none() {
                Ok(())
            } else {
                Err("A calculation value is not used with this calculation method".to_string())
            }
        }
        _ => Ok(()),
    }
}

pub fn default_calculation_int(method: &str) -> Option<i16> {
    match method {
        "decaying_average" | "standard_decaying_average" | "weighted_average" => Some(65),
        "n_mastery" => Some(5),
        _ => None,
    }
}

pub fn parse_ratings_param(param: &Param) -> Result<Vec<OutcomeRating>, Fallback> {
    let Param::List(items) = param else {
        return Err(Fallback::no_method_on("each", param));
    };
    let mut ratings = Vec::with_capacity(items.len());
    for item in items {
        let description = item
            .get("description")
            .and_then(Param::text)
            .unwrap_or("No Comment")
            .to_string();
        let points = item
            .get("points")
            .and_then(Param::text)
            .map(ruby_to_f)
            .unwrap_or(0.0);
        ratings.push(OutcomeRating {
            description,
            points,
            mastery: None,
            color: None,
        });
    }
    // `criterion[:ratings] = criterion[:ratings].sort_by { |r| r[:points] }.reverse`
    ratings.sort_by(|a, b| a.points.partial_cmp(&b.points).unwrap_or(std::cmp::Ordering::Equal));
    ratings.reverse();
    Ok(ratings)
}

pub fn ruby_to_f(s: &str) -> f64 {
    let s = s.trim();
    if s.is_empty() {
        return 0.0;
    }
    if let Ok(v) = s.parse::<f64>() {
        return v;
    }
    // Prefix float parse similar to Ruby String#to_f
    let mut end = 0;
    let bytes = s.as_bytes();
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end += 1;
    }
    let mut dot = false;
    while end < bytes.len() {
        match bytes[end] {
            b'0'..=b'9' => end += 1,
            b'.' if !dot => {
                dot = true;
                end += 1;
            }
            _ => break,
        }
    }
    s[..end].parse::<f64>().unwrap_or(0.0)
}

fn parse_optional_i16_param(p: Option<&Param>) -> Option<i16> {
    match p {
        None | Some(Param::Null) => None,
        Some(other) => {
            let s = other.text()?.trim();
            if s.is_empty() {
                None
            } else {
                Some(api::paginate::ruby_to_i(s) as i16)
            }
        }
    }
}

async fn update_action(call: Call, raw_id: String) -> Outcome {
    let id = parse_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(outcome) = db::find_active_outcome(pool, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let (gs, ors) = scope_for_outcome(&outcome, me);
    let mut perm = Perm::load(&call, gs, &ors).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.outcomes_rubrics.learning_outcomes[&id], me, "update"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if perm
        .account_feature_enabled(
            call.ctx.domain_root_account.id,
            "account_level_mastery_scales",
        )
        .await?
    {
        let err_msg = if call.params.has("mastery_points") {
            Some("Individual outcome mastery points cannot be modified.")
        } else if call.params.has("ratings") {
            Some("Individual outcome ratings cannot be modified.")
        } else if call.params.has("calculation_method") || call.params.has("calculation_int") {
            Some("Individual outcome calculation values cannot be modified.")
        } else {
            None
        };
        if let Some(msg) = err_msg {
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "error": msg }),
            )));
        }
    }

    let mut sanitized_desc: Option<String> = None;
    if let Some(desc) = call.params.get("description") {
        sanitized_desc = Some(crate::user_content::sanitize(desc)?);
    }

    let mut new_title = outcome.short_description.clone();
    if call.params.has("title") {
        new_title = call.params.get("title").unwrap_or("").to_string();
    }
    let mut new_display_name = outcome.display_name.clone();
    if call.params.has("display_name") {
        new_display_name = call.params.get("display_name").map(str::to_string);
    }
    let mut new_description = outcome.description.clone();
    if call.params.has("description") {
        new_description = sanitized_desc;
    }
    let mut new_vendor_guid = outcome.vendor_guid.clone();
    if call.params.has("vendor_guid") {
        new_vendor_guid = call.params.get("vendor_guid").map(str::to_string);
    }

    let mut new_data = outcome.data.clone();
    let criterion_changed = call.params.has("mastery_points") || call.params.has("ratings");
    if criterion_changed {
        let mut crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
        if let Some(rp) = call.params.value("ratings") {
            crit.ratings = parse_ratings_param(rp)?;
        }
        if crit.ratings.is_empty() && call.params.get("mastery_points").is_none() {
            return Err(Fallback::nil_method("[]"));
        }
        crit.points_possible = crit.ratings.first().map(|r| r.points);
        crit.mastery_points = if let Some(mp) = call.params.get("mastery_points") {
            Some(ruby_to_f(mp))
        } else {
            crit.points_possible
        };
        crit.description = new_title.clone();
        new_data = Some(crit.encode_into_data(outcome.data.as_deref())?);
    } else if new_title != outcome.short_description && outcome.data.is_some() {
        let mut crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
        crit.description = new_title.clone();
        new_data = Some(crit.encode_into_data(outcome.data.as_deref())?);
    }

    let content_changed = new_data != outcome.data
        || new_title != outcome.short_description
        || new_description != outcome.description;
    // Calculation method & int logic matching before_validation callbacks
    let root_for_ff = match (outcome.context_type.as_deref(), outcome.context_id) {
        (Some("Account"), Some(aid)) => perm
            .facts
            .accounts
            .get(&AccountId(aid))
            .and_then(|a| a.root)
            .map(|r| r.0)
            .filter(|&r| r != 0)
            .unwrap_or(aid),
        (Some("Course"), Some(cid)) => perm
            .facts
            .courses
            .get(&CourseId(cid))
            .map(|c| c.root_account.0)
            .unwrap_or(call.ctx.domain_root_account.id),
        _ => call.ctx.domain_root_account.id,
    };
    let new_decaying_ff = perm
        .account_feature_enabled(root_for_ff, "outcomes_new_decaying_average_calculation")
        .await?;

    let method_param_opt = if call.params.has("calculation_method") {
        match call.params.value("calculation_method") {
            None | Some(Param::Null) => Some(None),
            Some(v) => {
                let s = v.text().unwrap_or("");
                if s.is_empty() {
                    Some(None)
                } else {
                    Some(Some(s.to_string()))
                }
            }
        }
    } else {
        None
    };
    let int_provided = call.params.has("calculation_int");
    let raw_calc_method: Option<String> = match method_param_opt {
        Some(opt) => opt,
        None => outcome.calculation_method.clone(),
    };
    let mut calc_method_opt = raw_calc_method.map(|m| {
        if new_decaying_ff && m == "weighted_average" {
            "decaying_average".to_string()
        } else if !new_decaying_ff && m == "standard_decaying_average" {
            "decaying_average".to_string()
        } else {
            m
        }
    });
    let mut method_changed = calc_method_opt.as_deref() != outcome.calculation_method.as_deref();
    let mut calc_int = if int_provided {
        parse_optional_i16_param(call.params.value("calculation_int"))
    } else {
        outcome.calculation_int
    };
    let int_changed = calc_int != outcome.calculation_int;

    // infer_default_calculation_method: when !calculation_method_changed?, default nil method/int
    if !method_changed {
        if calc_method_opt.is_none() {
            calc_method_opt = Some(if new_decaying_ff {
                "standard_decaying_average".to_string()
            } else {
                "decaying_average".to_string()
            });
            method_changed = true;
        }
        if calc_int.is_none() && !int_provided {
            calc_int = default_calculation_int(calc_method_opt.as_deref().unwrap_or(""));
        }
    }
    let calc_method = calc_method_opt.unwrap_or_default();
    if method_changed && (!int_changed || matches!(calc_method.as_str(), "highest" | "latest")) {
        calc_int = default_calculation_int(&calc_method);
    }

    // Validations (Canvas ActiveModel::Errors JSON shape: {"errors": {attr: [{attribute, type, message}]}})
    let mut errors = Map::new();
    let mut add_err = |field: &str, msg: String| {
        let entry = json!({ "attribute": field, "type": msg, "message": msg });
        match errors.get_mut(field).and_then(Value::as_array_mut) {
            Some(arr) => arr.push(entry),
            None => {
                errors.insert(field.into(), Value::Array(vec![entry]));
            }
        }
    };
    if new_title.trim().is_empty() {
        add_err("short_description", "can't be blank".into());
    } else if new_title.chars().count() > 255 {
        add_err("short_description", "is too long (maximum is 255 characters)".into());
    }
    if let Some(ref desc) = new_description {
        if desc.chars().count() > 65535 {
            add_err("description", "is too long (maximum is 65535 characters)".into());
        }
    }
    if let Some(ref vg) = new_vendor_guid {
        if vg.chars().count() > 255 {
            add_err("vendor_guid", "is too long (maximum is 255 characters)".into());
        }
    }
    if let Some(ref dn) = new_display_name {
        if dn.chars().count() > 255 {
            add_err("display_name", "is too long (maximum is 255 characters)".into());
        }
    }
    if !CALCULATION_METHODS.contains(&calc_method.as_str()) {
        add_err(
            "calculation_method",
            "calculation_method must be one of the following: [\"decaying_average\", \"weighted_average\", \"standard_decaying_average\", \"n_mastery\", \"highest\", \"latest\", \"average\"]".into(),
        );
    } else if let Err(msg) = valid_calculation_int(&calc_method, calc_int) {
        add_err("calculation_int", msg);
    }

    if !errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "errors": Value::Object(errors) }),
        )));
    }

    // `LinkedAttachmentHandler`: only when `description` changes
    let assoc = if new_description != outcome.description {
        let context = outcome.context_type.as_deref().zip(outcome.context_id);
        Some(
            crate::user_content::plan_associations(
                &crate::user_content::Req::from(&call),
                new_description.as_deref(),
                &crate::user_content::Owner {
                    class: "LearningOutcome",
                    id: Some(outcome.id),
                    context,
                    root_account_id: outcome.root_account_ids.as_ref().and_then(|r| r.first().copied()),
                    concern: None,
                },
                call.ctx.login.as_ref().map(|l| l.user.id),
            )
            .await?,
        )
    } else {
        None
    };
    let updated = if outcome.short_description == new_title
        && outcome.display_name == new_display_name
        && outcome.description == new_description
        && outcome.vendor_guid == new_vendor_guid
        && outcome.data == new_data
        && outcome.calculation_method.as_deref() == Some(calc_method.as_str())
        && outcome.calculation_int == calc_int
    {
        outcome.clone()
    } else {
        writes::update_outcome(
        pool,
        &UpdateOutcome {
            id: outcome.id,
            short_description: &new_title,
            display_name: new_display_name.as_deref(),
            description: new_description.as_deref(),
            vendor_guid: new_vendor_guid.as_deref(),
            data: new_data.as_deref(),
            calculation_method: &calc_method,
            calculation_int: calc_int,
            now: call.ctx.clock.now_naive(),
        },
    )
    .await?
    };
    if let Some(a) = assoc {
        a.apply(&crate::user_content::Req::from(&call), updated.id)
            .await
            .map_err(Fallback::after_write)?;
    }

    let now = call.ctx.clock.now_naive();
    if content_changed {
        super::callbacks::propagate_changes_to_rubrics(&call, &perm, &updated, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    super::callbacks::maybe_rollup_calculation(
        &call,
        &perm,
        outcome.context_type.as_deref().zip(outcome.context_id),
        outcome.id,
        outcome.calculation_method.as_deref(),
        &calc_method,
        outcome.calculation_int,
        calc_int,
        outcome.data.as_deref(),
        new_data.as_deref(),
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    render_single_outcome(&call, &mut perm, &updated, me)
        .await
        .map_err(Fallback::after_write)
}

async fn alignments_action(call: Call, raw_course_id: String) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let has_assignment = call.params.get("assignment_id").is_some_and(|s| !s.is_empty());
    let has_student = call.params.get("student_id").is_some_and(|s| !s.is_empty());

    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = scope_for_context(&ctx, me);
    let mut perm = Perm::load(&call, scope.clone(), &OutcomesRubricsScope::default()).await?;
    let can_manage = perm
        .context_grants_any(&ctx, me, &["manage_grades", "view_all_grades"])
        .await?;
    let pool = call.ctx.app.db.default_pool();

    if has_assignment && !has_student {
        if !can_manage {
            return Ok(call.error(ApiError::Json(
                StatusCode::UNAUTHORIZED,
                json!({ "message": "Unauthorized" }),
            )));
        }
        let aid = api::paginate::ruby_to_i(call.params.get("assignment_id").unwrap_or(""));
        if aid <= 0 {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "assignment_id is required" }),
            )));
        }
        let Some(assignment) = db::find_active_course_assignment(pool, course.id, aid).await? else {
            return Ok(call.error(ApiError::Json(
                StatusCode::NOT_FOUND,
                json!({ "message": "Assignment not found or does not belong to course" }),
            )));
        };
        let rows = db::assignment_alignments_for_course(pool, course.id, assignment.id).await?;
        let out: Vec<Value> = rows
            .into_iter()
            .map(|r| {
                json!({
                    "learning_outcome_id": r.learning_outcome_id,
                    "title": r.title,
                    "assignment_id": r.assignment_id,
                    "submission_types": r.submission_types,
                    "url": format!("{}/courses/{}/assignments/{}", call.origin, course.id, r.assignment_id),
                })
            })
            .collect();
        return Ok(call.json(Value::Array(out)));
    }

    if !has_student {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "student_id or assignment_id is required" }),
        )));
    }

    let student_id = api::paginate::ruby_to_i(call.params.get("student_id").unwrap_or(""));
    if !can_manage {
        let enrollments = db::course_user_enrollments(pool, course.id, &[student_id]).await?;
        if enrollments.is_empty() {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "specified users not enrolled"));
        }
        scope.enrollments = enrollments.iter().map(|(eid, _)| *eid).collect();
        let mut perm2 = Perm::load(&call, scope, &OutcomesRubricsScope::default()).await?;
        let readable = perm2
            .ask(|p| {
                enrollments.iter().all(|(eid, _)| {
                    p.facts
                        .group_facts
                        .enrollments
                        .get(eid)
                        .is_some_and(|e| p.grants(e, me, "read_grades"))
                })
            })
            .await?;
        if !readable {
            return Ok(reject(
                &call,
                StatusCode::FORBIDDEN,
                "not authorized to read grades for specified users",
            ));
        }
    }

    // Validate student exists (Rails `User.find(student_id)` inside `find_outcomes_service_assignment_alignments`)
    if !db::user_exists(pool, student_id).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": format!("Couldn't find User with 'id'={student_id}") }),
        )));
    }

    // Check Outcomes Service quiz_lti assignments
    if perm
        .account_feature_enabled(course.root_account_id, "outcome_service_results_to_canvas")
        .await?
        && db::course_has_quiz_lti_assignments(pool, course.id).await?
    {
        return Err(Fallback("outcomes_service assignment alignments"));
    }

    let assignment_filter = if has_assignment {
        let aid = api::paginate::ruby_to_i(call.params.get("assignment_id").unwrap_or(""));
        if aid > 0 {
            if db::find_active_course_assignment(pool, course.id, aid)
                .await?
                .is_none()
            {
                return Ok(call.error(ApiError::Json(
                    StatusCode::NOT_FOUND,
                    json!({ "message": "Assignment not found or does not belong to course" }),
                )));
            }
            Some(aid)
        } else {
            None
        }
    } else {
        None
    };

    let mut out: Vec<Value> = Vec::new();
    let assign_rows = db::student_assignment_alignments(
        pool,
        course.id,
        student_id,
        assignment_filter,
        !can_manage,
    )
    .await?;
    for r in assign_rows {
        out.push(json!({
            "learning_outcome_id": r.learning_outcome_id,
            "title": r.title,
            "assignment_id": r.assignment_id,
            "submission_types": r.submission_types,
            "url": format!("{}/courses/{}/assignments/{}", call.origin, course.id, r.assignment_id),
        }));
    }

    let quiz_rows = db::student_quiz_alignments(
        pool,
        course.id,
        student_id,
        assignment_filter,
        !can_manage,
    )
    .await?;
    // Deduplicate per quiz + outcome_id (Rails does `bank_ids.uniq` then `pluck(:learning_outcome_id)`)
    let mut seen_quiz_outcome: HashSet<(i64, i64)> = HashSet::new();
    for r in quiz_rows {
        if seen_quiz_outcome.insert((r.quiz_id, r.learning_outcome_id)) {
            out.push(json!({
                "learning_outcome_id": r.learning_outcome_id,
                "title": r.quiz_title,
                "assignment_id": r.assignment_id,
                "submission_types": "online_quiz",
                "url": format!("{}/courses/{}/quizzes/{}", call.origin, course.id, r.quiz_id),
            }));
        }
    }

    if assignment_filter.is_none() {
        let la_rows = db::student_live_assessment_alignments(pool, course.id, student_id).await?;
        for r in la_rows {
            out.push(json!({
                "learning_outcome_id": r.learning_outcome_id,
                "title": r.title,
                "submission_types": "magic_marker",
                "assessment_id": r.assessment_id,
            }));
        }
    }

    Ok(call.json(Value::Array(out)))
}
