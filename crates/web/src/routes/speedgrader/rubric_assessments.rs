//! `POST /courses/{course_id}/rubric_associations/{rubric_association_id}/assessments`
//! (`RubricAssessmentsController#create` -> `#update`).

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::speedgrader_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, SgPerm, account_service_enabled, anonymize_students,
    anonymous_moderated_submission_comments_json, can_view_other_grader_identities, course_grants,
    filter_visible_comments, generate_anonymous_id, grade_as_group, grader_ids_to_anonymous_ids,
    json_f64, map_by_id, not_found, opt_time, parse_id_or_404, permits_moderation,
    provisional_grade_attributes, require_user, rubric_assessment_as_json, unauthorized,
    unique_i64s, value_to_boolean, yaml_to_json,
};
use super::json::rubric_association_as_json;
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

pub async fn create_rubric_assessment(
    State(app): State<AppState>,
    Path((course_id, association_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        create_action(call, course_id, association_id)
    })
    .await
}

async fn create_action(
    call: Call,
    course_raw: String,
    association_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(cid) = parse_id_or_404(&course_raw) else {
        return Ok(not_found(&call));
    };
    let Some(assoc_id) = parse_id_or_404(&association_raw) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return Ok(not_found(&call));
    };
    let Some(assoc) = db::find_rubric_association_in_course(pool, course.id, assoc_id).await?
    else {
        return Ok(not_found(&call));
    };
    if assoc.association_type != "Assignment" || assoc.purpose.as_deref() != Some("grading") {
        return Err(Fallback("rubric_assessments#create non-assignment association"));
    }
    let Some(assignment) = db::assignment_by_id(pool, assoc.association_id).await? else {
        return Ok(not_found(&call));
    };
    let Some(rubric) = db::find_rubric(pool, assoc.rubric_id).await? else {
        return Ok(not_found(&call));
    };

    // If `id` param was passed on create (rare), fall back to Rails update flow
    if call.params.get("id").is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("rubric_assessments#create with existing id"));
    }

    let Some(Param::Hash(ra_params)) = call.params.value("rubric_assessment") else {
        return Ok(not_found(&call));
    };

    // Resolve `user_id` or `anonymous_id`
    let target_user_id: i64 = if let Some(uid_p) = ra_params.get("user_id") {
        match uid_p {
            Param::Str(s) | Param::Num(s) => match parse_id_or_404(s) {
                Some(id) => id,
                None => return Ok(not_found(&call)),
            },
            _ => return Ok(not_found(&call)),
        }
    } else if let Some(anon_p) = ra_params.get("anonymous_id") {
        let anon_str = match anon_p {
            Param::Str(s) | Param::Num(s) if !s.is_empty() => s.as_str(),
            _ => return Ok(not_found(&call)),
        };
        match db::find_submission_by_anonymous_id(pool, assignment.id, anon_str).await? {
            Some(s) => s.user_id,
            None => return Ok(not_found(&call)),
        }
    } else {
        return Ok(not_found(&call));
    };

    let assessment_type = match ra_params.get("assessment_type") {
        Some(Param::Str(s)) if !s.is_empty() => s.as_str(),
        _ => return Err(Fallback("rubric_assessments#create missing assessment_type")),
    };

    if grade_as_group(&assignment) {
        return Err(Fallback("rubric_assessments#create group assignment"));
    }

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;

    let provisional = call
        .params
        .value("provisional")
        .is_some_and(value_to_boolean);
    let mark_final = provisional
        && call.params.value("final").is_some_and(value_to_boolean)
        && perm
            .ask(|p| permits_moderation(p, &assignment, me))
            .await?;
    let graded_anonymously = call
        .params
        .value("graded_anonymously")
        .is_some_and(value_to_boolean);

    // Check `user_can_assess_for?` BEFORE writes
    let can_manage_grades = perm
        .ask(|p| course_grants(p, course.id, me, "manage_grades"))
        .await?;
    let can_assess = if can_manage_grades {
        true
    } else {
        let incomplete_assessors =
            db::incomplete_assessment_request_assessor_ids(pool, assoc.id, target_user_id).await?;
        incomplete_assessors.contains(&me)
    };
    if !can_assess {
        return Ok(unauthorized(&call));
    }

    // Peer review assessments update assessment_requests & may trigger PeerReview::SubmissionCreatorService
    if assessment_type != "grading" && assessment_type != "provisional_grade" {
        return Err(Fallback("rubric_assessments#create peer_review or self_assessment"));
    }

    // Parse rubric criteria from `rubrics.data` YAML
    let criteria = parse_rubric_criteria(rubric.data.as_deref())?;
    if criteria.iter().any(|c| c.learning_outcome_id.is_some()) {
        return Err(Fallback("rubric_assessments#create learning_outcome_results"));
    }

    let outcome_extra_credit = perm.course_flag(course.id, "outcome_extra_credit").await?;
    let (ratings_ruby, ratings_json, score, replace_ratings, wants_save_comment) =
        build_ratings(&criteria, ra_params, outcome_extra_credit);
    if wants_save_comment {
        return Err(Fallback("rubric_assessments#create save_comment"));
    }

    // Find submission for target_user (if none exists, let Rails find_or_create_submission create it cleanly)
    let Some(submission) = db::find_submission_by_user(pool, assignment.id, target_user_id).await?
    else {
        return Err(Fallback("rubric_assessments#create creates submission"));
    };

    // If non-provisional + `use_for_grading` + score changed, `RubricAssessment#update_artifact`
    // calls `assignment.grade_student` -> `GradeCalculator`. Hand that write to Rails until GradeCalculator lands.
    let use_for_grading = assoc.use_for_grading.unwrap_or(false);
    if !provisional && use_for_grading && !assignment.has_sub_assignments.unwrap_or(false) {
        let score_changed = submission.score != score;
        if score_changed {
            return Err(Fallback("rubric_assessments#create use_for_grading score recalculation"));
        }
    }

    // If provisional & moderated: check grader slot availability (if full, hand to Rails for exact error payload)
    let now = call.ctx.clock.now_naive();
    if provisional && assignment.moderated_grading {
        let mod_graders = db::moderation_graders_for_assignment(pool, assignment.id).await?;
        let existing_mg = mod_graders.iter().find(|mg| mg.user_id == me);
        let needs_slot = match existing_mg {
            None => true,
            Some(mg) => !mg.slot_taken,
        };
        if needs_slot && assignment.final_grader_id != Some(me) {
            let taken_count = mod_graders
                .iter()
                .filter(|mg| mg.slot_taken && assignment.final_grader_id != Some(mg.user_id))
                .count() as i32;
            if taken_count >= assignment.grader_count {
                return Err(Fallback("rubric_assessments#create max graders reached"));
            }
        }
        match existing_mg {
            None => {
                let existing_anon: Vec<String> =
                    mod_graders.iter().map(|mg| mg.anonymous_id.clone()).collect();
                let new_anon = generate_anonymous_id(&existing_anon);
                db::create_moderation_grader(pool, assignment.id, me, &new_anon, true, now)
                    .await?;
            }
            Some(mg) if !mg.slot_taken => {
                db::update_moderation_grader_slot(pool, mg.id, true, now).await?;
            }
            _ => {}
        }
    }

    // Resolve artifact (`Submission` or `ModeratedGrading::ProvisionalGrade`)
    let mut pg_opt: Option<db::ProvisionalGradeRow> = None;
    let (artifact_id, artifact_type, artifact_attempt) = if provisional {
        let sub_pgs = db::provisional_grades_for_submission(pool, submission.id).await?;
        let existing_pg = if mark_final {
            sub_pgs.iter().find(|pg| pg.r#final).cloned()
        } else {
            sub_pgs
                .iter()
                .find(|pg| !pg.r#final && pg.scorer_id == me)
                .cloned()
        };
        let pg = match existing_pg {
            Some(pg) => pg,
            None => {
                if mark_final && !sub_pgs.iter().any(|pg| !pg.r#final) {
                    return Err(Fallback("rubric_assessments#create final without non-final pg"));
                }
                let created = db::insert_provisional_grade(
                    pool,
                    submission.id,
                    me,
                    mark_final,
                    None,
                    None,
                    None,
                    Some(graded_anonymously),
                    now,
                )
                .await?;
                db::delete_non_permanent_moderation_ignores(pool, assignment.id).await?;
                db::touch_submissions(pool, &[submission.id], now).await?;
                created
            }
        };
        let id = pg.id;
        pg_opt = Some(pg);
        (id, "ModeratedGrading::ProvisionalGrade", None)
    } else {
        (submission.id, "Submission", submission.attempt)
    };

    // Upsert `rubric_assessments`
    let unique_per_asset = assoc.purpose.as_deref() == Some("grading") && assessment_type == "grading";
    let existing_ra = db::find_rubric_assessment_by_key(
        pool,
        assoc.id,
        artifact_id,
        artifact_type,
        assessment_type,
        if unique_per_asset { None } else { Some(me) },
    )
    .await?;

    let data_yaml = if replace_ratings {
        Some(yaml::encode_ruby(&RubyValue::Array(ratings_ruby)))
    } else {
        existing_ra.as_ref().and_then(|r| r.data.clone())
    };
    let final_score = if replace_ratings {
        score
    } else {
        existing_ra.as_ref().and_then(|r| r.score)
    };
    let hide_points = assoc.hide_points.unwrap_or(false);
    let root_account_id = assoc.root_account_id.unwrap_or(course.root_account_id);

    let saved_ra = match existing_ra {
        Some(ra) => {
            db::update_rubric_assessment(
                pool,
                ra.id,
                me,
                final_score,
                data_yaml.as_deref(),
                artifact_attempt,
                hide_points,
                now,
            )
            .await?
        }
        None => {
            db::insert_rubric_assessment(
                pool,
                target_user_id,
                rubric.id,
                assoc.id,
                final_score,
                data_yaml.as_deref(),
                artifact_id,
                artifact_type,
                assessment_type,
                me,
                artifact_attempt,
                hide_points,
                root_account_id,
                now,
            )
            .await?
        }
    };

    // Update provisional grade score if `use_for_grading` on provisional assessment
    if let Some(ref mut pg) = pg_opt {
        if use_for_grading && pg.score != final_score {
            if assignment.grading_type.as_deref() != Some("points") {
                return Err(Fallback("rubric_assessments#create non-points score_to_grade"));
            }
            let inferred_grade = final_score.map(format_points_grade);
            *pg = db::update_provisional_grade_score(
                pool,
                pg.id,
                final_score,
                inferred_grade.as_deref(),
                Some(now),
                now,
            )
            .await?;
            db::delete_non_permanent_moderation_ignores(pool, assignment.id).await?;
        }
        db::touch_submissions(pool, &[submission.id], now).await?;
    } else {
        db::touch_submissions(pool, &[submission.id], now).await?;
    }

    // Reload submission after touch & build response matching `RubricAssessmentsController#update`
    let reloaded_sub = db::find_submission_by_id(pool, submission.id)
        .await?
        .unwrap_or(submission);
    let all_comments = db::all_comments_for_submissions(pool, &[reloaded_sub.id]).await?;
    let mod_graders = if assignment.moderated_grading {
        db::moderation_graders_for_assignment(pool, assignment.id).await?
    } else {
        vec![]
    };
    let grader_anon_map = grader_ids_to_anonymous_ids(&mod_graders);
    let anon_students_flag = anonymize_students(pool, &assignment).await?;
    let avatars_service = account_service_enabled(pool, course.account_id, "avatars").await?;

    let is_active_related = assoc.workflow_state == "active"
        && pg_opt.is_none()
        && !assignment.grade_group_students_individually.unwrap_or(false);
    let related_sub_ras = if is_active_related {
        db::rubric_assessments_for_submission(pool, reloaded_sub.id).await?
    } else {
        vec![]
    };

    let mut user_ids = vec![me, target_user_id, saved_ra.assessor_id];
    for c in &all_comments {
        if let Some(aid) = c.author_id {
            user_ids.push(aid);
        }
    }
    for ra in &related_sub_ras {
        user_ids.push(ra.assessor_id);
    }
    let users_by_id = map_by_id(db::users_by_ids(pool, &unique_i64s(user_ids)).await?, |u| u.id);

    let mut student_ids_to_anon: HashMap<i64, Option<String>> = HashMap::new();
    student_ids_to_anon.insert(reloaded_sub.user_id, reloaded_sub.anonymous_id.clone());

    let enc_key = call
        .ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .unwrap_or("");

    let mut resp_obj = rubric_assessment_as_json(&saved_ra, &users_by_id);
    // Insert `ratings` before `assessor_name` and add `related_group_submissions_and_assessments`
    let assessor_name = resp_obj.shift_remove("assessor_name").unwrap_or(Value::Null);
    resp_obj.insert(
        "ratings".into(),
        if replace_ratings {
            Value::Array(ratings_json)
        } else {
            resp_obj.get("data").cloned().unwrap_or(Value::Null)
        },
    );
    resp_obj.insert("assessor_name".into(), assessor_name);
    let related_json = if is_active_related {
        let ras_wrapped: Vec<Value> = related_sub_ras
            .iter()
            .map(|ra| json!({ "rubric_assessment": Value::Object(rubric_assessment_as_json(ra, &users_by_id)) }))
            .collect();
        vec![json!({
            "submission": { "submission": Value::Object(submission_attrs_map(&reloaded_sub)) },
            "rubric_assessments": ras_wrapped,
        })]
    } else {
        vec![]
    };
    resp_obj.insert(
        "related_group_submissions_and_assessments".into(),
        Value::Array(related_json),
    );
    resp_obj.insert("rubric_association".into(), rubric_association_as_json(&assoc));

    let (comments_json, can_see_graders) = perm
        .ask(|p| {
            let visible = filter_visible_comments(p, &assignment, &reloaded_sub, &all_comments, me);
            let cj = anonymous_moderated_submission_comments_json(
                p,
                &assignment,
                &visible,
                me,
                avatars_service,
                anon_students_flag,
                enc_key,
                &student_ids_to_anon,
                &grader_anon_map,
                &users_by_id,
            );
            let can_see = can_view_other_grader_identities(p, &assignment, me);
            (cj, can_see)
        })
        .await?;

    let use_body_wc = perm.site_admin_flag("use_body_word_count").await?;
    let sub_versions = db::versions_for_submissions(pool, &[reloaded_sub.id]).await?;
    let mut artifact_obj = submission_full_as_json(&reloaded_sub, &sub_versions, use_body_wc);
    if let Some(ref pg) = pg_opt {
        for (k, v) in provisional_grade_attributes(pg, &reloaded_sub) {
            artifact_obj.insert(k, v);
        }
        if assignment.moderated_grading && !can_see_graders {
            if let Some(anon) = grader_anon_map.get(&me) {
                resp_obj.insert("anonymous_assessor_id".into(), json!(anon));
            }
        }
    }
    artifact_obj.insert("submission_comments".into(), Value::Array(comments_json));
    resp_obj.insert("artifact".into(), Value::Object(artifact_obj));

    Ok(call.json(Value::Object(resp_obj)))
}

// ============================================================================
// Rubric criteria parsing & rating evaluation
// ============================================================================

struct CriterionRating {
    id: String,
    points: f64,
    description: String,
}

struct Criterion {
    id: String,
    points: f64,
    learning_outcome_id: Option<i64>,
    ignore_for_scoring: bool,
    mastery_points: Option<f64>,
    criterion_use_range: bool,
    ratings: Vec<CriterionRating>,
}

fn parse_rubric_criteria(raw: Option<&str>) -> Result<Vec<Criterion>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let parsed = yaml::decode(s).map_err(|_| Fallback("rubric data YAML"))?;
    let val = yaml_to_json(&parsed);
    let arr = val
        .as_array()
        .ok_or(Fallback("rubric data not array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(m) = item.as_object() else { continue };
        let id = m
            .get("id")
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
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
                        .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
                        .unwrap_or_default();
                    let rpts = rm.get("points").and_then(Value::as_f64).unwrap_or(0.0);
                    let rdesc = rm
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    ratings.push(CriterionRating {
                        id: rid,
                        points: rpts,
                        description: rdesc,
                    });
                }
            }
        }
        out.push(Criterion {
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

fn param_str(p: Option<&Param>) -> Option<&str> {
    match p {
        Some(Param::Str(s) | Param::Num(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    }
}

fn build_ratings(
    criteria: &[Criterion],
    ra_params: &indexmap::IndexMap<String, Param>,
    outcome_extra_credit: bool,
) -> (Vec<RubyValue>, Vec<Value>, Option<f64>, bool, bool) {
    let mut ratings_ruby = Vec::new();
    let mut ratings_json = Vec::new();
    let mut total_score: Option<f64> = None;
    let mut replace_ratings = false;
    let mut wants_save_comment = false;

    for crit in criteria {
        let key = format!("criterion_{}", crit.id);
        let Some(Param::Hash(data)) = ra_params.get(&key) else {
            continue;
        };
        replace_ratings = true;
        if param_str(data.get("save_comment")) == Some("1") {
            wants_save_comment = true;
        }
        let points_str = param_str(data.get("points"));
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

        let mut rating_id = param_str(data.get("rating_id")).map(str::to_string);
        let mut description = param_str(data.get("description")).map(str::to_string);
        let comments = match data.get("comments") {
            Some(Param::Str(s)) => Some(s.clone()),
            _ => None,
        };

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
            .map(escape_html_basic);

        // Build Ruby YAML hash (symbol keys, matching Rails `RubricAssociation#assess`)
        let mut rhash: Vec<(RubyValue, RubyValue)> = Vec::new();
        let mut jmap = Map::new();

        rhash.push((
            RubyValue::Symbol("id".into()),
            rating_id.as_deref().map_or(RubyValue::Nil, |s| RubyValue::Str(s.into())),
        ));
        jmap.insert("id".into(), json!(rating_id));

        if has_score {
            let pts = points.unwrap_or(0.0);
            rhash.push((RubyValue::Symbol("points".into()), RubyValue::Float(pts)));
            jmap.insert("points".into(), json_f64(pts));
        }

        rhash.push((RubyValue::Symbol("criterion_id".into()), RubyValue::Str(crit.id.clone())));
        jmap.insert("criterion_id".into(), json!(crit.id));

        rhash.push((
            RubyValue::Symbol("learning_outcome_id".into()),
            crit.learning_outcome_id.map_or(RubyValue::Nil, RubyValue::Int),
        ));
        jmap.insert("learning_outcome_id".into(), json!(crit.learning_outcome_id));

        if crit.ignore_for_scoring {
            rhash.push((RubyValue::Symbol("ignore_for_scoring".into()), RubyValue::Bool(true)));
            jmap.insert("ignore_for_scoring".into(), json!(true));
        }

        rhash.push((RubyValue::Symbol("description".into()), RubyValue::Str(final_desc.clone())));
        jmap.insert("description".into(), json!(final_desc));

        rhash.push((RubyValue::Symbol("comments_enabled".into()), RubyValue::Bool(true)));
        jmap.insert("comments_enabled".into(), json!(true));

        rhash.push((
            RubyValue::Symbol("comments".into()),
            comments.as_deref().map_or(RubyValue::Nil, |s| RubyValue::Str(s.into())),
        ));
        jmap.insert("comments".into(), json!(comments));

        if let (Some(mp), Some(pts)) = (crit.mastery_points, points) {
            let above = pts > mp;
            rhash.push((RubyValue::Symbol("above_threshold".into()), RubyValue::Bool(above)));
            jmap.insert("above_threshold".into(), json!(above));
        }

        if let Some(ref html) = comments_html {
            rhash.push((RubyValue::Symbol("comments_html".into()), RubyValue::Str(html.clone())));
            jmap.insert("comments_html".into(), json!(html));
        }

        ratings_ruby.push(RubyValue::Hash(rhash));
        ratings_json.push(Value::Object(jmap));
    }

    (ratings_ruby, ratings_json, total_score, replace_ratings, wants_save_comment)
}

fn escape_html_basic(s: &str) -> String {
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

pub(crate) fn format_points_grade(score: f64) -> String {
    let rounded = (score * 100.0).round() / 100.0;
    if (rounded - rounded.trunc()).abs() < f64::EPSILON {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

pub(crate) fn submission_attrs_map(sub: &db::SgSubmission) -> Map<String, Value> {
    let turnitin = sub
        .turnitin_data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or_else(|| Value::Object(Map::new()));
    let mut m = Map::new();
    m.insert("id".into(), json!(sub.id));
    m.insert("body".into(), json!(sub.body));
    m.insert("url".into(), json!(sub.url));
    m.insert("attachment_id".into(), json!(sub.attachment_id));
    m.insert("grade".into(), json!(sub.grade));
    m.insert("score".into(), sub.score.map_or(Value::Null, json_f64));
    m.insert("submitted_at".into(), opt_time(sub.submitted_at));
    m.insert("assignment_id".into(), json!(sub.assignment_id));
    m.insert("user_id".into(), json!(sub.user_id));
    m.insert("submission_type".into(), json!(sub.submission_type));
    m.insert("workflow_state".into(), json!(sub.workflow_state));
    m.insert("created_at".into(), opt_time(sub.created_at));
    m.insert("updated_at".into(), opt_time(sub.updated_at));
    m.insert("group_id".into(), json!(sub.group_id));
    m.insert("attachment_ids".into(), json!(sub.attachment_ids));
    m.insert("processed".into(), json!(sub.processed));
    m.insert(
        "grade_matches_current_submission".into(),
        json!(sub.grade_matches_current_submission),
    );
    m.insert(
        "published_score".into(),
        sub.published_score.map_or(Value::Null, json_f64),
    );
    m.insert("published_grade".into(), json!(sub.published_grade));
    m.insert("graded_at".into(), opt_time(sub.graded_at));
    m.insert(
        "student_entered_score".into(),
        sub.student_entered_score.map_or(Value::Null, json_f64),
    );
    m.insert("grader_id".into(), json!(sub.grader_id));
    m.insert("media_comment_id".into(), json!(sub.media_comment_id));
    m.insert("media_comment_type".into(), json!(sub.media_comment_type));
    m.insert("quiz_submission_id".into(), json!(sub.quiz_submission_id));
    m.insert(
        "submission_comments_count".into(),
        json!(sub.submission_comments_count),
    );
    m.insert("attempt".into(), json!(sub.attempt));
    m.insert("media_object_id".into(), json!(sub.media_object_id));
    m.insert("turnitin_data".into(), turnitin);
    m.insert("cached_due_date".into(), opt_time(sub.cached_due_date));
    m.insert("excused".into(), json!(sub.excused));
    m.insert("graded_anonymously".into(), json!(sub.graded_anonymously));
    m.insert("late_policy_status".into(), json!(sub.late_policy_status));
    m.insert(
        "points_deducted".into(),
        sub.points_deducted.map_or(Value::Null, json_f64),
    );
    m.insert("grading_period_id".into(), json!(sub.grading_period_id));
    m.insert("seconds_late_override".into(), json!(sub.seconds_late_override));
    m.insert("lti_user_id".into(), json!(sub.lti_user_id));
    m.insert("anonymous_id".into(), json!(sub.anonymous_id));
    m.insert("last_comment_at".into(), opt_time(sub.last_comment_at));
    m.insert("extra_attempts".into(), json!(sub.extra_attempts));
    m.insert("posted_at".into(), opt_time(sub.posted_at));
    m.insert("cached_quiz_lti".into(), json!(sub.cached_quiz_lti));
    m.insert("cached_tardiness".into(), json!(sub.cached_tardiness));
    m.insert("course_id".into(), json!(sub.course_id));
    m.insert("root_account_id".into(), json!(sub.root_account_id));
    m.insert("redo_request".into(), json!(sub.redo_request.unwrap_or(false)));
    m.insert(
        "resource_link_lookup_uuid".into(),
        json!(sub.resource_link_lookup_uuid),
    );
    m.insert("proxy_submitter_id".into(), json!(sub.proxy_submitter_id));
    m.insert(
        "custom_grade_status_id".into(),
        json!(sub.custom_grade_status_id),
    );
    m.insert("sticker".into(), json!(sub.sticker));
    m.insert("body_word_count".into(), json!(sub.body_word_count));
    m.insert("lti_id".into(), json!(sub.lti_id));
    m.insert("real_submitter_id".into(), json!(sub.real_submitter_id));
    m.insert("posted_comments_at".into(), opt_time(sub.posted_comments_at));
    m
}

fn submission_full_as_json(
    sub: &db::SgSubmission,
    versions: &[db::SgVersionRow],
    use_body_wc: bool,
) -> Map<String, Value> {
    let mut m = submission_attrs_map(sub);
    let history: Vec<Value> = if versions.is_empty() {
        let mut inner = submission_attrs_map(sub);
        inner.insert("versioned_attachments".into(), Value::Array(vec![]));
        vec![json!({ "submission": Value::Object(inner) })]
    } else {
        let parse_ver = |ver: &db::SgVersionRow| -> db::SgSubmission {
            let parsed = ver
                .yaml
                .as_deref()
                .map(super::common::parse_yaml_object)
                .unwrap_or_default();
            let mut vsub = sub.clone();
            vsub.submitted_at = parsed
                .get("submitted_at")
                .and_then(super::json::parse_version_time);
            vsub.workflow_state = parsed
                .get("workflow_state")
                .and_then(Value::as_str)
                .unwrap_or("unsubmitted")
                .to_string();
            vsub.grade = parsed.get("grade").and_then(Value::as_str).map(str::to_string);
            vsub.grade_matches_current_submission = parsed
                .get("grade_matches_current_submission")
                .and_then(Value::as_bool);
            vsub.graded_at = parsed
                .get("graded_at")
                .and_then(super::json::parse_version_time);
            vsub.submission_type = parsed
                .get("submission_type")
                .and_then(Value::as_str)
                .map(str::to_string);
            vsub.score = parsed.get("score").and_then(Value::as_f64);
            vsub.published_score = parsed.get("published_score").and_then(Value::as_f64);
            vsub.published_grade = parsed
                .get("published_grade")
                .and_then(Value::as_str)
                .map(str::to_string);
            vsub.points_deducted = parsed.get("points_deducted").and_then(Value::as_f64);
            vsub.excused = parsed.get("excused").and_then(Value::as_bool);
            if let Some(t) = parsed
                .get("updated_at")
                .and_then(super::json::parse_version_time)
            {
                vsub.updated_at = Some(t);
            }
            vsub.attempt = parsed.get("attempt").and_then(Value::as_i64).map(|n| n as i32);
            vsub.posted_at = parsed
                .get("posted_at")
                .and_then(super::json::parse_version_time);
            vsub.body = parsed.get("body").and_then(Value::as_str).map(str::to_string);
            vsub.grader_id = parsed.get("grader_id").and_then(Value::as_i64);
            vsub
        };
        let mut seen_ts = std::collections::HashSet::new();
        let mut selected: Vec<db::SgSubmission> = Vec::new();
        for ver in versions.iter().rev() {
            let vsub = parse_ver(ver);
            if let Some(ts) = vsub.submitted_at.map(|t| t.and_utc().timestamp()) {
                if seen_ts.insert(ts) {
                    selected.push(vsub);
                }
            }
        }
        if selected.is_empty() {
            selected.push(parse_ver(&versions[0]));
        }
        selected.sort_by_key(|v| v.submitted_at);
        selected
            .into_iter()
            .map(|vsub| {
                let mut inner = submission_attrs_map(&vsub);
                inner.insert("versioned_attachments".into(), Value::Array(vec![]));
                json!({ "submission": Value::Object(inner) })
            })
            .collect()
    };
    let entered_sc = match (sub.score, sub.points_deducted) {
        (Some(s), Some(d)) => Some(s + d),
        (s, _) => s,
    };
    let entered_gr = if sub.points_deducted.is_some_and(|d| d > 0.0) {
        entered_sc.map(format_points_grade)
    } else {
        sub.grade.clone()
    };
    m.insert("submission_history".into(), Value::Array(history));
    m.insert("attachments".into(), Value::Array(vec![]));
    m.insert("entered_score".into(), entered_sc.map_or(Value::Null, json_f64));
    m.insert("entered_grade".into(), json!(entered_gr));
    m.insert(
        "word_count".into(),
        json!(super::json::submission_word_count_pub(sub, use_body_wc)),
    );
    m
}
