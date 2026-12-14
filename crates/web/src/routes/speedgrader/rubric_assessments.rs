//! `POST /courses/{course_id}/rubric_associations/{rubric_association_id}/assessments`
//! (`RubricAssessmentsController#create` -> `#update`).

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, RubyValue};
use canvas_db::grade_calculator::ruby_round;
use canvas_db::speedgrader_rows as db;
use canvas_db::submissions_grading::{self, GradeStudentOpts};
use canvas_db::submissions_rows as sdb;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, SgPerm, account_service_enabled, anonymize_students,
    anonymous_moderated_submission_comments_json, can_view_other_grader_identities, course_grants,
    filter_visible_comments, generate_anonymous_id, grade_as_group, grader_ids_to_anonymous_ids,
    json_f64, map_by_id, opt_time, parse_id_or_404, permits_moderation,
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
        upsert_course_action(call, course_id, Some(association_id), None)
    })
    .await
}

pub(super) async fn upsert_course_action(
    call: Call,
    course_raw: String,
    association_raw: Option<String>,
    existing_id_raw: Option<String>,
) -> Outcome {
    use canvas_db::rubric_assessments_extra as edb;

    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(cid) = parse_id_or_404(&course_raw) else {
        return super::rubric_assessments_extra::ra_not_found(&call);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return super::rubric_assessments_extra::ra_not_found(&call);
    };
    let at = Some(("Course", course.id));
    let assoc_str = match association_raw.as_deref().or_else(|| call.params.get("rubric_association_id")) {
        Some(s) if !s.is_empty() => s,
        _ => return super::rubric_assessments_extra::ra_not_found_at(&call, at),
    };
    let Some(assoc_id) = parse_id_or_404(assoc_str) else {
        return super::rubric_assessments_extra::ra_not_found_at(&call, at);
    };
    let Some(assoc) = db::find_rubric_association_in_course(pool, course.id, assoc_id).await?
    else {
        return super::rubric_assessments_extra::ra_not_found_at(&call, at);
    };

    // `@assessment = @association.rubric_assessments.where(id: params[:id]).first`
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

    if assoc.association_type != "Assignment" {
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'find_asset_for_assessment' for association object".into(),
        ));
    }
    let Some(assignment) = db::assignment_by_id(pool, assoc.association_id).await? else {
        return super::rubric_assessments_extra::ra_not_found_at(&call, at);
    };
    let Some(rubric) = db::find_rubric(pool, assoc.rubric_id).await? else {
        return super::rubric_assessments_extra::ra_not_found_at(&call, at);
    };

    let ra_params_opt = match call.params.value("rubric_assessment") {
        Some(Param::Hash(h)) => Some(h),
        _ => None,
    };

    // `user_id = @assessment.present? ? @assessment.user_id : resolve_user_id`
    let target_user_id: i64 = if let Some(uid) = existing_by_id.as_ref().and_then(|ra| ra.user_id) {
        uid
    } else {
        let Some(ra_params) = ra_params_opt else {
            return super::rubric_assessments_extra::ra_not_found_at(&call, at);
        };
        if let Some(uid_p) = ra_params.get("user_id") {
            match uid_p {
                Param::Str(s) | Param::Num(s) => match parse_id_or_404(s) {
                    Some(id) => id,
                    None => return super::rubric_assessments_extra::ra_not_found_at(&call, at),
                },
                _ => return super::rubric_assessments_extra::ra_not_found_at(&call, at),
            }
        } else if let Some(anon_p) = ra_params.get("anonymous_id") {
            let anon_str = match anon_p {
                Param::Str(s) | Param::Num(s) if !s.is_empty() => s.as_str(),
                _ => return super::rubric_assessments_extra::ra_not_found_at(&call, at),
            };
            match db::find_submission_by_anonymous_id(pool, assignment.id, anon_str).await? {
                Some(s) => s.user_id,
                None => return super::rubric_assessments_extra::ra_not_found_at(&call, at),
            }
        } else {
            return super::rubric_assessments_extra::ra_not_found_at(&call, at);
        }
    };

    let mut scope_users = vec![UserId(me)];
    if let Some(ref ra) = existing_by_id {
        if ra.assessor_id != me {
            scope_users.push(UserId(ra.assessor_id));
        }
    }
    let scope = GroupScope {
        users: scope_users,
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;

    // `if @assessment && !authorized_action(@assessment, @current_user, :update)`
    if let Some(ref ra) = existing_by_id {
        let can_update = if ra.assessor_id == me {
            true
        } else {
            let assessor_id = ra.assessor_id;
            perm.ask(|p| {
                course_grants(p, course.id, me, "manage_rubrics")
                    && course_grants(p, course.id, assessor_id, "manage_rubrics")
            })
            .await?
        };
        if !can_update {
            return Ok(unauthorized(&call));
        }
    }

    let assessment_type_opt = ra_params_opt.and_then(|h| match h.get("assessment_type") {
        Some(Param::Str(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    });

    let is_group_graded = grade_as_group(&assignment);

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
    let (can_manage_grades, is_account_admin) = perm
        .ask(|p| {
            let mg = course_grants(p, course.id, me, "manage_grades");
            let adm = p
                .facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| super::common::course_account_membership_allows(p, c, UserId(me), None));
            (mg, adm)
        })
        .await?;
    let can_assess = if can_manage_grades {
        true
    } else {
        let incomplete_assessors =
            db::incomplete_assessment_request_assessor_ids(pool, assoc.id, target_user_id).await?;
        if incomplete_assessors.contains(&me) {
            true
        } else if assessment_type_opt == Some("self_assessment")
            && assignment.rubric_self_assessment_enabled.unwrap_or(false)
            && me == target_user_id
        {
            !db::has_self_assessment_for_user(pool, assoc.id, me).await?
        } else {
            false
        }
    };
    if !can_assess {
        return Ok(unauthorized(&call));
    }

    let Some(assessment_type) = assessment_type_opt else {
        return Err(Fallback::raised(
            "RuntimeError",
            "Assessment type required for assessing".into(),
        ));
    };

    let empty_hash = indexmap::IndexMap::new();
    let ra_params = ra_params_opt.unwrap_or(&empty_hash);

    // Parse rubric criteria from `rubrics.data` YAML
    let criteria = parse_rubric_criteria(rubric.data.as_deref())?;

    let outcome_extra_credit = perm.course_flag(course.id, "outcome_extra_credit").await?;
    let (ratings_ruby, ratings_json, score, replace_ratings, saved_comments_to_add, assessed_ratings) =
        build_ratings(&criteria, ra_params, outcome_extra_credit, assessment_type);

    let now = call.ctx.clock.now_naive();
    let submission = match db::find_submission_by_user(pool, assignment.id, target_user_id).await? {
        Some(sub) => sub,
        None => {
            if db::users_by_ids(pool, &[target_user_id]).await?.is_empty() {
                return super::rubric_assessments_extra::ra_not_found_at(&call, at);
            }
            submissions_grading::find_or_create_submission_full(
                pool,
                course.id,
                assignment.id,
                target_user_id,
                course.root_account_id,
                now,
            )
            .await?;
            db::find_submission_by_user(pool, assignment.id, target_user_id)
                .await?
                .ok_or(Fallback::NOT_FOUND)?
        }
    };
    let use_for_grading = assoc.use_for_grading.unwrap_or(false);
    let unique_per_asset = assoc.purpose.as_deref() == Some("grading") && assessment_type == "grading";

    // Pre-write checks for non-provisional submission assessments so we never mutate before a Fallback.
    let pre_existing_ra = if !provisional {
        db::find_rubric_assessment_by_key(
            pool,
            assoc.id,
            submission.id,
            "Submission",
            assessment_type,
            if unique_per_asset { None } else { Some(me) },
        )
        .await?
    } else {
        None
    };

    let pre_final_score = if replace_ratings {
        score
    } else {
        pre_existing_ra.as_ref().and_then(|r| r.score)
    };
    let rounded_final_score = pre_final_score.map(|s| ruby_round(s, 4));

    let will_grade_submission = !provisional
        && use_for_grading
        && !assignment.has_sub_assignments.unwrap_or(false)
        && can_manage_grades
        && submission.score != rounded_final_score;

    // Pre-check assessment_requests that will be completed on save (e.g. peer reviews)
    let pending_ars = if !provisional {
        db::assessment_requests_for_completion(
            pool,
            (assoc.workflow_state == "active").then_some(assoc.id),
            pre_existing_ra.as_ref().map(|r| r.id),
            me,
            submission.id,
            "Submission",
        )
        .await?
    } else {
        vec![]
    };
    // `PeerReview::SubmissionCreatorService` facts, read before any write.
    let mut peer_review_subs = Vec::new();
    for pr_sub_id in pending_ars.iter().filter_map(|ar| ar.peer_review_sub_assignment_id) {
        if peer_review_subs.iter().any(|(id, _)| *id == pr_sub_id) {
            continue;
        }
        let Some(facts) =
            canvas_db::graphql_w12_writes::peer_review_service_facts(pool, assignment.id, pr_sub_id, me)
                .await?
        else {
            continue;
        };
        peer_review_subs.push((pr_sub_id, facts));
    }

    // Pre-check learning_outcome_results side effects (only for non-provisional grading assessments)
    let aligned_outcome_ids: Vec<i64> = if replace_ratings {
        unique_i64s(assessed_ratings.iter().filter_map(|r| r.learning_outcome_id))
    } else {
        pre_existing_ra
            .as_ref()
            .and_then(|r| r.data.as_deref())
            .map(extract_outcome_ids_from_yaml)
            .unwrap_or_default()
    };
    let should_track_outcomes = !aligned_outcome_ids.is_empty()
        && !provisional
        && assessment_type != "peer_review"
        && assessment_type != "self_assessment";

    let mut outcomes = OutcomeTracker::default();
    if should_track_outcomes && assoc.workflow_state == "active" {
        outcomes = OutcomeTracker::plan(
            pool,
            &perm,
            &course,
            assignment.id,
            assoc.id,
            &aligned_outcome_ids,
            target_user_id,
            submission.attempt.unwrap_or(1),
        )
        .await?;
    }

    // Pre-load provisional grades and reject final without non-final BEFORE writing `moderation_graders`.
    let sub_pgs = if provisional {
        db::provisional_grades_for_submission(pool, submission.id).await?
    } else {
        Vec::new()
    };
    let existing_pg = if provisional {
        if mark_final {
            sub_pgs.iter().find(|pg| pg.r#final).cloned()
        } else {
            sub_pgs
                .iter()
                .find(|pg| !pg.r#final && pg.scorer_id == me)
                .cloned()
        }
    } else {
        None
    };

    // If provisional & moderated: check grader slot availability before mutating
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
                let mut res = call.enc.render(
                    StatusCode::FORBIDDEN,
                    json!({
                        "errors": {
                            "base": "The maximum number of graders has been reached for this assignment.",
                            "error_code": "MAX_GRADERS_REACHED"
                        }
                    }),
                );
                let h = res.headers_mut();
                h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
                h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
                return Ok(res);
            }
        }
        if existing_pg.is_none() && mark_final && !sub_pgs.iter().any(|pg| !pg.r#final) {
            let mut res = call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({
                    "errors": {
                        "base": "Cannot give a final mark for a student with no other provisional grades",
                        "error_code": Value::Null
                    }
                }),
            );
            let h = res.headers_mut();
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
            return Ok(res);
        }
        match existing_mg {
            None => {
                let existing_anon: Vec<String> =
                    mod_graders.iter().map(|mg| mg.anonymous_id.clone()).collect();
                let new_anon = generate_anonymous_id(&existing_anon);
                // write-safety: Rails' rerun finds the grader
                db::create_moderation_grader(pool, assignment.id, me, &new_anon, true, now)
                    .await?;
            }
            Some(mg) if !mg.slot_taken => {
                // write-safety: Rails' rerun finds the slot taken
                db::update_moderation_grader_slot(pool, mg.id, true, now).await?;
            }
            _ => {}
        }
    }

    // Resolve artifact (`Submission` or `ModeratedGrading::ProvisionalGrade`)
    let mut pg_opt: Option<db::ProvisionalGradeRow> = None;
    let (artifact_id, artifact_type, artifact_attempt) = if provisional {
        let pg = match existing_pg {
            Some(pg) => pg,
            None => {
                if mark_final && !sub_pgs.iter().any(|pg| !pg.r#final) {
                    let mut res = call.enc.render(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "errors": {
                                "base": "Cannot give a final mark for a student with no other provisional grades",
                                "error_code": Value::Null
                            }
                        }),
                    );
                    let h = res.headers_mut();
                    h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
                    h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
                    return Ok(res);
                }
                let created = db::insert_provisional_grade(
                    pool,
                    submission.id,
                    me,
                    mark_final,
                    None,
                    None,
                    None,
                    None,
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
    let existing_ra = if !provisional {
        pre_existing_ra
    } else {
        db::find_rubric_assessment_by_key(
            pool,
            assoc.id,
            artifact_id,
            artifact_type,
            assessment_type,
            if unique_per_asset { None } else { Some(me) },
        )
        .await?
    };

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
    let final_score_rounded = final_score.map(|s| ruby_round(s, 4));
    let hide_points = assoc.hide_points.unwrap_or(false);
    let root_account_id = assoc.root_account_id.unwrap_or(course.root_account_id);

    let mut assoc = assoc;
    if !saved_comments_to_add.is_empty() {
        let new_summary = merge_saved_comments(assoc.summary_data.as_deref(), &saved_comments_to_add);
        db::update_rubric_association_summary_data(pool, assoc.id, &new_summary, now).await?;
        assoc.summary_data = Some(new_summary);
    }

    let saved_ra = match existing_ra {
        Some(ra) => {
            db::update_rubric_assessment(
                pool,
                ra.id,
                replace_ratings,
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

    // `before_save :mark_unread_assessments`
    if !provisional && replace_ratings {
        let any_comments_or_points = assessed_ratings.iter().any(|r| {
            r.points.is_some()
                || r.comments
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty())
        });
        if any_comments_or_points {
            let post_manually = db::assignment_post_manually(pool, course.id, assignment.id).await?;
            let content_posted = if post_manually {
                submission.posted_at.is_some()
            } else {
                true
            };
            sdb::participate_submission(
                pool,
                submission.id,
                course.id,
                target_user_id,
                root_account_id,
                "rubric",
                "unread",
                content_posted,
                now,
            )
            .await?;
        }
    }

    // `after_save :update_assessment_requests`
    for ar in &pending_ars {
        db::complete_assessment_request(
            pool,
            ar.id,
            saved_ra.id,
            me,
            ar.workflow_state == "assigned",
            now,
        )
        .await?;
    }

    // `PeerReview::SubmissionCreatorService#call` per completed peer review request.
    for (pr_sub_id, facts) in &peer_review_subs {
        submit_peer_review(&call, assignment.id, course.id, *pr_sub_id, facts, me, now).await.map_err(Fallback::after_write)?;
    }

    // `after_save :update_artifact`
    if let Some(ref mut pg) = pg_opt {
        if use_for_grading && pg.score != final_score_rounded {
            let inferred_grade = if let Some(sc) = final_score_rounded {
                let gtype = assignment.grading_type.as_deref().unwrap_or("points");
                if gtype == "points" {
                    Some(format_points_grade(sc))
                } else if let (Some(g_asg), Some(g_course)) = (
                    submissions_grading::load_grading_assignment(pool, assignment.id).await?,
                    submissions_grading::load_grading_course(pool, course.id).await?,
                ) {
                    let gs = submissions_grading::resolve_grading_standard_or_default(
                        pool, &g_asg, &g_course, now,
                    )
                    .await?;
                    Some(submissions_grading::score_to_grade(
                        sc,
                        None,
                        g_asg.points_possible,
                        g_asg.grading_type_str(),
                        &gs,
                    ))
                } else {
                    Some(format_points_grade(sc))
                }
            } else {
                None
            };
            *pg = db::update_provisional_grade_score(
                pool,
                pg.id,
                final_score_rounded,
                inferred_grade.as_deref(),
                Some(now),
                now,
            )
            .await?;
            db::delete_non_permanent_moderation_ignores(pool, assignment.id).await?;
        }
        db::touch_submissions(pool, &[submission.id], now).await?;
    } else if will_grade_submission {
        let post_manually = db::assignment_post_manually(pool, course.id, assignment.id).await?;
        let discussion_checkpoints_enabled = perm
            .account_flag(course.root_account_id, "discussion_checkpoints")
            .await?;
        let opts = GradeStudentOpts {
            grader_id: me,
            score: final_score_rounded,
            post_manually,
            discussion_checkpoints_enabled,
            grader_is_account_admin: is_account_admin,
            request_id: "MISSING",
            ..GradeStudentOpts::default()
        };
        let ignore_unposted_anonymous = perm
            .account_flag(course.root_account_id, "grade_calc_ignore_unposted_anonymous")
            .await?;
        let graded_sub_ids = crate::routes::modules::module_action::with_module_actions(
            &call.ctx,
            submissions_grading::grade_student_with_flags(
                pool,
                assignment.id,
                target_user_id,
                &opts,
                ignore_unposted_anonymous,
                now,
            ),
        )
        .await?
        // `can_grade_submission_in_rust` checked the grade before any write
        .map_err(Fallback::after_write)?;
        if !graded_anonymously {
            db::clear_submissions_graded_anonymously(pool, &graded_sub_ids).await?;
        } else {
            db::set_submissions_graded_anonymously(pool, &graded_sub_ids, true).await?;
        }
    } else {
        db::touch_submissions(pool, &[submission.id], now).await?;
    }

    // Group assignment (`!grade_group_students_individually`): mirror assessment to sibling group members
    let mut group_member_sub_ids: Vec<i64> = vec![submission.id];
    if is_group_graded && !provisional {
        if let Some(gid) = submission.group_id {
            let members = db::group_member_user_ids(pool, gid).await?;
            for member_id in members {
                if member_id == target_user_id {
                    continue;
                }
                let m_sub_id = canvas_db::submissions_rows::find_or_create_submission_minimal(
                    pool,
                    course.id,
                    assignment.id,
                    member_id,
                    root_account_id,
                    now,
                )
                .await?;
                group_member_sub_ids.push(m_sub_id);
                let existing_m = db::find_rubric_assessment_by_key(
                    pool,
                    assoc.id,
                    m_sub_id,
                    "Submission",
                    assessment_type,
                    (assessment_type != "grading").then_some(me),
                )
                .await?;
                match existing_m {
                    Some(ex) => {
                        let _ = db::update_rubric_assessment(
                            pool,
                            ex.id,
                            replace_ratings,
                            me,
                            final_score,
                            data_yaml.as_deref(),
                            artifact_attempt,
                            hide_points,
                            now,
                        )
                        .await?;
                    }
                    None => {
                        let _ = db::insert_rubric_assessment(
                            pool,
                            member_id,
                            rubric.id,
                            assoc.id,
                            final_score,
                            data_yaml.as_deref(),
                            m_sub_id,
                            "Submission",
                            assessment_type,
                            me,
                            artifact_attempt,
                            hide_points,
                            root_account_id,
                            now,
                        )
                        .await?;
                    }
                }
                if !provisional && assessment_type == "grading" && !assignment.muted.unwrap_or(false) {
                    let _ = canvas_db::submissions_rows::participate_submission(
                        pool,
                        m_sub_id,
                        course.id,
                        member_id,
                        root_account_id,
                        "rubric",
                        "unread",
                        true,
                        now,
                    )
                    .await;
                }
            }
        }
    }

    // `after_save :track_outcomes`
    if should_track_outcomes {
        // Ratings to inspect for outcome alignment updates (matches Rails `(data || []).each`)
        let ratings_for_outcomes: Vec<(String, Option<i64>, Option<f64>)> = if replace_ratings {
            assessed_ratings
                .iter()
                .map(|r| (r.criterion_id.clone(), r.learning_outcome_id, r.points))
                .collect()
        } else {
            extract_ratings_from_yaml(saved_ra.data.as_deref())
        };
        outcomes
            .write(
                pool,
                &OutcomeWrite {
                    assoc: &assoc,
                    criteria: &criteria,
                    ratings: &ratings_for_outcomes,
                    user_id: target_user_id,
                    artifact_id: saved_ra.id,
                    attempt: submission.attempt.unwrap_or(1),
                    submitted_at: submission.submitted_at,
                    hide_points,
                    root_account_id,
                    now,
                },
            )
            .await?;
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
    let mut related_entries: Vec<(db::SgSubmission, Vec<db::SgRubricAssessment>)> = Vec::new();
    if is_active_related {
        for &gid_sub in &group_member_sub_ids {
            let sub_row = if gid_sub == reloaded_sub.id {
                reloaded_sub.clone()
            } else {
                match db::find_submission_by_id(pool, gid_sub).await? {
                    Some(s) => s,
                    None => continue,
                }
            };
            let ras = db::rubric_assessments_for_submission(pool, gid_sub).await?;
            related_entries.push((sub_row, ras));
        }
    }

    let mut user_ids = vec![me, target_user_id, saved_ra.assessor_id];
    for c in &all_comments {
        if let Some(aid) = c.author_id {
            user_ids.push(aid);
        }
    }
    for (_, ras) in &related_entries {
        for ra in ras {
            user_ids.push(ra.assessor_id);
        }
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
    let related_json: Vec<Value> = if is_active_related {
        related_entries
            .iter()
            .map(|(sub_row, ras)| {
                let ras_wrapped: Vec<Value> = ras
                    .iter()
                    .map(|ra| {
                        json!({ "rubric_assessment": Value::Object(rubric_assessment_as_json(ra, &users_by_id)) })
                    })
                    .collect();
                json!({
                    "submission": { "submission": Value::Object(submission_attrs_map(sub_row)) },
                    "rubric_assessments": ras_wrapped,
                })
            })
            .collect()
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

    let mut resp = call.json(Value::Object(resp_obj));
    resp.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    resp.headers_mut().insert(
        axum::http::header::PRAGMA,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    Ok(resp)
}

// ============================================================================
// Rubric criteria parsing & rating evaluation
// ============================================================================

/// `RubricAssessment#track_outcomes` -> `update_outcomes_for_assessment`
/// for a `Submission` artifact. [`OutcomeTracker::plan`] runs every check
/// that hands the request to Rails before anything is written;
/// [`OutcomeTracker::write`] then creates or updates the results.
#[derive(Default)]
pub(super) struct OutcomeTracker {
    alignments: Vec<db::OutcomeAlignmentRow>,
    existing_by_tag: HashMap<i64, db::ExistingLorRow>,
    outcomes_by_id: HashMap<i64, db::LearningOutcomeScoringRow>,
    rollup_course_id: Option<i64>,
    /// `(points_possible, mastery_points)` from resolved `OutcomeProficiency` when
    /// `account_level_mastery_scales` is enabled.
    proficiency_scoring: Option<(f64, f64)>,
}

pub(super) struct OutcomeWrite<'a> {
    pub assoc: &'a db::SgRubricAssociation,
    pub criteria: &'a [Criterion],
    pub ratings: &'a [(String, Option<i64>, Option<f64>)],
    pub user_id: i64,
    pub artifact_id: i64,
    pub attempt: i32,
    pub submitted_at: Option<chrono::NaiveDateTime>,
    pub hide_points: bool,
    pub root_account_id: i64,
    pub now: chrono::NaiveDateTime,
}

impl OutcomeTracker {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn plan(
        pool: &canvas_db::PgPool,
        perm: &SgPerm<'_>,
        course: &db::SgCourse,
        assignment_id: i64,
        assoc_id: i64,
        outcome_ids: &[i64],
        user_id: i64,
        _new_attempt: i32,
    ) -> Result<Self, Fallback> {
        let mut t = Self::default();
        if outcome_ids.is_empty() {
            return Ok(t);
        }
        if perm.site_admin_flag("outcomes_rollup_propagation").await? {
            t.rollup_course_id = Some(course.id);
        }
        if perm
            .account_flag(course.root_account_id, "account_level_mastery_scales")
            .await?
        {
            t.proficiency_scoring = proficiency_scoring(pool, course.id, course.account_id).await?;
        }
        t.alignments = db::assignment_outcome_alignments(pool, assignment_id, outcome_ids).await?;
        for al in &t.alignments {
            if let Some(existing) =
                db::find_rubric_outcome_result(pool, al.id, assoc_id, user_id).await?
            {
                t.existing_by_tag.insert(al.id, existing);
            }
        }
        if !t.alignments.is_empty() {
            let oids = unique_i64s(t.alignments.iter().map(|a| a.learning_outcome_id));
            t.outcomes_by_id =
                map_by_id(db::learning_outcomes_scoring_by_ids(pool, &oids).await?, |o| o.id);
        }
        Ok(t)
    }

    pub(super) async fn write(
        &mut self,
        pool: &canvas_db::PgPool,
        w: &OutcomeWrite<'_>,
    ) -> Result<(), Fallback> {
        if self.alignments.is_empty() {
            return Ok(());
        }
        let target_users = db::full_users_by_ids(pool, &[w.user_id]).await?;
        let (target_name, target_uuid) = target_users
            .first()
            .map(|u| (u.name.as_deref().unwrap_or(""), u.uuid.as_deref()))
            .unwrap_or(("", None));
        let assoc_title = w.assoc.title.as_deref().unwrap_or("");
        let lor_title = truncate_text(&format!("{target_name}, {assoc_title}"), 250);
        for (_, lo_id_opt, _) in w.ratings {
            let Some(lo_id) = lo_id_opt else { continue };
            for al in &self.alignments {
                if al.learning_outcome_id != *lo_id {
                    continue;
                }
                let crit = w
                    .criteria
                    .iter()
                    .find(|c| c.learning_outcome_id == Some(al.learning_outcome_id));
                let (possible, score_val, mastery) = if let Some(c) = crit {
                    let crit_score = w
                        .ratings
                        .iter()
                        .find(|(cid, _, _)| cid == &c.id)
                        .and_then(|(_, _, pts)| *pts);
                    let threshold = c.mastery_points.unwrap_or(c.points);
                    let m = crit_score.map(|s| s >= threshold);
                    (Some(c.points), crit_score, m)
                } else {
                    (None, None, None)
                };
                let (o_pp, o_mp) = self
                    .outcomes_by_id
                    .get(&al.learning_outcome_id)
                    .map(|o| parse_outcome_scoring(o.data.as_deref()))
                    .unwrap_or((None, None));
                let percent = calculate_outcome_percent(
                    score_val,
                    possible,
                    al.mastery_score,
                    o_pp,
                    o_mp,
                    self.proficiency_scoring,
                );
                let existing = self.existing_by_tag.get(&al.id);
                let existing_id = existing.map(|e| e.id);
                if let Some(ex) = existing.filter(|e| e.attempt.is_some_and(|a| w.attempt < a)) {
                    let versions = db::learning_outcome_result_versions(pool, ex.id).await?;
                    if let Some((vid, raw_yaml)) = versions.into_iter().find(|(_, y)| {
                        y.contains(&format!("attempt: {}", w.attempt))
                    }) {
                        let mut updated_yaml = raw_yaml;
                        if let Some(sc) = score_val {
                            updated_yaml.push_str(&format!("\nscore: {sc}\n"));
                        }
                        let _ = db::update_version_yaml(pool, vid, &updated_yaml, w.now).await;
                    }
                    continue;
                }
                let lor_input = db::RubricOutcomeResultInput {
                    content_tag_id: al.id,
                    learning_outcome_id: al.learning_outcome_id,
                    user_id: w.user_id,
                    user_uuid: target_uuid,
                    title: &lor_title,
                    context_id: al.context_id,
                    context_type: &al.context_type,
                    association_id: w.assoc.id,
                    artifact_id: w.artifact_id,
                    score: score_val,
                    possible,
                    percent,
                    mastery,
                    attempt: w.attempt,
                    submitted_at: w.submitted_at,
                    assessed_at: w.now,
                    hide_points: w.hide_points,
                    hidden: w.assoc.hide_outcome_results.unwrap_or(false),
                    root_account_id: w.root_account_id,
                    now: w.now,
                };
                if existing_id.is_none() {
                    if let Some(conflict_id) = db::find_conflicting_assignment_lor_id(
                        pool,
                        w.assoc.association_id,
                        al.learning_outcome_id,
                        w.user_id,
                        w.assoc.id,
                    )
                    .await?
                    {
                        db::update_conflicting_lor_score(pool, conflict_id, score_val, possible, percent, w.now)
                            .await?;
                        let _ = db::insert_deleted_rubric_outcome_result(pool, &lor_input).await?;
                        continue;
                    }
                }
                let saved_lor_id = db::upsert_rubric_outcome_result(
                    pool,
                    existing_id,
                    &lor_input,
                )
                .await?;
                version_outcome_result(pool, saved_lor_id, existing_id.is_none(), w.now).await.map_err(crate::api::Fallback::after_write)?;
                self.existing_by_tag.entry(al.id).or_insert(db::ExistingLorRow {
                    id: saved_lor_id,
                    attempt: Some(w.attempt),
                });
            }
        }
        if let Some(cid) = self.rollup_course_id {
            crate::routes::outcomes_rubrics::callbacks::enqueue_student_rollups(
                pool, cid, &[w.user_id], w.now,
            )
            .await.map_err(Fallback::after_write)?;
        }
        Ok(())
    }
}

/// Maximum and mastery points from the nearest course or account scale.
pub(crate) async fn proficiency_scoring(
    pool: &canvas_db::PgPool, course_id: i64, account_id: i64,
) -> Result<Option<(f64, f64)>, Fallback> {
    use canvas_db::outcomes_rubrics_rows as or_db;
    let mut ratings = None;
    if let Some(p) = or_db::find_outcome_proficiency(pool, "Course", course_id, true).await? {
        ratings = Some(or_db::proficiency_ratings(pool, p.id).await?);
    } else {
        let chain = or_db::account_chain_ids(pool, account_id).await?;
        for &aid in &chain {
            if let Some(p) = or_db::find_outcome_proficiency(pool, "Account", aid, true).await? {
                ratings = Some(or_db::proficiency_ratings(pool, p.id).await?);
                break;
            }
        }
    }
    if let Some(rs) = ratings {
        if let (Some(pp), Some(mp)) = (
            rs.first().map(|r| r.points),
            rs.iter().find(|r| r.mastery).map(|r| r.points),
        ) {
            return Ok(Some((pp, mp)));
        }
    }
    Ok(None)
}

/// `LearningOutcomeResult`'s `simply_versioned` (no `keep`): the save in
/// `save_to_version` writes a version of the row as saved.
async fn version_outcome_result(
    pool: &canvas_db::PgPool,
    id: i64,
    new_record: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    // The attributes RubricAssessment#create_outcome_result touched first.
    write_result_version(pool, "learning_outcome_results", "LearningOutcomeResult", id, new_record,
        &[
            "content_tag_id",
            "workflow_state",
            "user_uuid",
            "artifact_id",
            "artifact_type",
            "context_id",
            "context_type",
            "possible",
            "score",
            "mastery",
            "attempt",
            "submitted_at",
            "title",
            "hide_points",
            "hidden",
            "assessed_at",
        ], now).await
}

pub(crate) async fn write_result_version(
    pool: &canvas_db::PgPool, table: &'static str, model: &'static str, id: i64,
    new_record: bool, leading: &[&str], now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignment_versions as versions;
    let attrs = versions::load_table_attrs(pool, table, id)
        .await
        .map_err(Fallback::after_write)?;
    let yaml = if new_record {
        attrs.new_record_version_yaml()
    } else {
        attrs.version_yaml(leading)
    };
    let mut tx = pool.begin().await.map_err(canvas_db::Error::from)?;
    versions::insert_typed_version(&mut tx, model, id, &yaml, i32::MAX, now)
        .await
        .map_err(canvas_db::Error::from)?;
    tx.commit().await.map_err(canvas_db::Error::from)?;
    Ok(())
}

struct CriterionRating {
    id: String,
    points: f64,
    description: String,
}

pub(super) struct Criterion {
    id: String,
    points: f64,
    points_is_int: bool,
    learning_outcome_id: Option<i64>,
    ignore_for_scoring: bool,
    mastery_points: Option<f64>,
    criterion_use_range: bool,
    ratings: Vec<CriterionRating>,
}

/// Once the assessor has completed the required reviews, submit the peer review
/// sub assignment at the `required`-th earliest rubric assessment time.
async fn submit_peer_review(
    call: &Call,
    parent_id: i64,
    course_id: i64,
    pr_sub_id: i64,
    facts: &canvas_db::graphql_w12_writes::PeerReviewServiceFacts,
    assessor_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::submissions_grading as sg;
    if !(facts.parent_active && facts.parent_peer_reviews && facts.pr_active && facts.assessor_active && facts.pr_unsubmitted) {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let (count, times) = if facts.parent_has_rubric {
        db::completed_review_rubric_times(pool, parent_id, assessor_id).await?
    } else {
        db::completed_review_comment_times(pool, parent_id, assessor_id).await?
    };
    let required = i64::from(facts.peer_review_count);
    if count < required {
        return Ok(());
    }
    let submitted_at = times.iter().take(required.max(0) as usize).max().copied();
    let (_, post_manually) = canvas_db::graphql_w12_writes::assignment_due_and_post_manually(pool, pr_sub_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let ek = crate::routes::submissions::sub_encryption_key(call)?.to_string();
    let opts = sg::SubmitHomeworkOpts {
        submission_type: Some("peer_review"),
        body: None,
        url: None,
        attachment_ids: None,
        media_comment_id: None,
        media_comment_type: None,
        submitted_at,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date: facts.pr_due_at,
        post_manually,
        discussion_checkpoints_enabled: false,
        encryption_key: &ek,
        request_id: "MISSING",
    };
    let res = crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::submit_homework(pool, pr_sub_id, assessor_id, &opts, now))
        .await?
        .map_err(Fallback::after_write)?;
    crate::routes::lti::notify_asset_processors_ctx(&call.ctx, pr_sub_id, res.primary_sub_id).await.map_err(crate::routes::lti::after_notify)?;
    crate::routes::submissions::enqueue_submission_save_jobs(pool, course_id, &res.all_sub_ids, now).await
}

fn json_truthy_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "t" | "yes"),
        Value::Number(n) => n.as_i64() == Some(1),
        _ => false,
    }
}

pub(super) fn parse_rubric_criteria(raw: Option<&str>) -> Result<Vec<Criterion>, Fallback> {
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
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
            .unwrap_or_default();
        let points_val = m.get("points");
        let points_is_int = points_val.is_some_and(|v| v.is_i64() || v.is_u64());
        let points = points_val.and_then(Value::as_f64).unwrap_or(0.0);
        let learning_outcome_id = m.get("learning_outcome_id").and_then(Value::as_i64);
        let ignore_for_scoring = m
            .get("ignore_for_scoring")
            .is_some_and(json_truthy_bool);
        let mastery_points = m.get("mastery_points").and_then(Value::as_f64);
        let criterion_use_range = m
            .get("criterion_use_range")
            .is_some_and(json_truthy_bool);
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
            points_is_int,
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

struct AssessedRating {
    criterion_id: String,
    learning_outcome_id: Option<i64>,
    points: Option<f64>,
    comments: Option<String>,
}

fn build_ratings(
    criteria: &[Criterion],
    ra_params: &indexmap::IndexMap<String, Param>,
    outcome_extra_credit: bool,
    assessment_type: &str,
) -> (Vec<RubyValue>, Vec<Value>, Option<f64>, bool, Vec<(String, String)>, Vec<AssessedRating>) {
    let mut ratings_ruby = Vec::new();
    let mut ratings_json = Vec::new();
    let mut assessed = Vec::new();
    let mut total_score: Option<f64> = None;
    let mut replace_ratings = false;
    let mut saved_comments_to_add: Vec<(String, String)> = Vec::new();

    for crit in criteria {
        let key = format!("criterion_{}", crit.id);
        let Some(Param::Hash(data)) = ra_params.get(&key) else {
            continue;
        };
        replace_ratings = true;
        let points_str = param_str(data.get("points"));
        let has_score = points_str.is_some();
        let mut points_as_int: Option<i64> = None;
        let points = points_str.map(|s| {
            let raw = s.trim().parse::<f64>().unwrap_or(0.0);
            if crit.learning_outcome_id.is_some() && !outcome_extra_credit {
                // Ruby `[criterion.points, data[:points].to_f].min` returns `criterion.points`
                // (preserving Integer type) whenever `criterion.points <= raw`.
                if crit.points <= raw {
                    if crit.points_is_int {
                        points_as_int = Some(crit.points as i64);
                    }
                    crit.points
                } else {
                    raw
                }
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
        if param_str(data.get("save_comment")) == Some("1")
            && assessment_type != "peer_review"
            && comments.as_deref().is_some_and(|c| !c.trim().is_empty())
        {
            if let Some(ref c) = comments {
                saved_comments_to_add.push((crit.id.clone(), c.clone()));
            }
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
            if let Some(iv) = points_as_int {
                rhash.push((RubyValue::Symbol("points".into()), RubyValue::Int(iv)));
                jmap.insert("points".into(), json!(iv));
            } else {
                let pts = points.unwrap_or(0.0);
                rhash.push((RubyValue::Symbol("points".into()), RubyValue::Float(pts)));
                jmap.insert("points".into(), json_f64(pts));
            }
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

        assessed.push(AssessedRating {
            criterion_id: crit.id.clone(),
            learning_outcome_id: crit.learning_outcome_id,
            points,
            comments,
        });
        ratings_ruby.push(RubyValue::Hash(rhash));
        ratings_json.push(Value::Object(jmap));
    }

    (
        ratings_ruby,
        ratings_json,
        total_score,
        replace_ratings,
        saved_comments_to_add,
        assessed,
    )
}

fn merge_saved_comments(raw: Option<&str>, additions: &[(String, String)]) -> String {
    use canvas_core::yaml::Value as Yaml;
    use std::collections::BTreeSet;

    let mut top_entries: Vec<(Yaml, Yaml)> = match raw.filter(|s| !s.trim().is_empty()) {
        Some(s) => match yaml::decode(s) {
            Ok(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
            _ => vec![],
        },
        None => vec![],
    };

    let sc_idx = top_entries
        .iter()
        .position(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "saved_comments"));
    let mut sc_entries: Vec<(Yaml, Yaml)> = match sc_idx {
        Some(i) => match top_entries.remove(i).1 {
            Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => e,
            _ => vec![],
        },
        None => vec![],
    };

    for (cid, comment) in additions {
        let existing_idx = sc_entries
            .iter()
            .position(|(k, _)| matches!(k, Yaml::Str(s) | Yaml::Symbol(s) if s == cid));
        let mut set: BTreeSet<String> = match existing_idx {
            Some(i) => match sc_entries.remove(i).1 {
                Yaml::Array(arr) => arr
                    .into_iter()
                    .filter_map(|v| match v {
                        Yaml::Str(s) if !s.trim().is_empty() && s != "No Details" => Some(s),
                        _ => None,
                    })
                    .collect(),
                _ => BTreeSet::new(),
            },
            None => BTreeSet::new(),
        };
        if !comment.trim().is_empty() && comment != "No Details" {
            set.insert(comment.clone());
        }
        let arr: Vec<Yaml> = set.into_iter().map(Yaml::Str).collect();
        sc_entries.push((Yaml::Str(cid.clone()), Yaml::Array(arr)));
    }

    top_entries.push((Yaml::Symbol("saved_comments".into()), Yaml::Hash(sc_entries)));
    yaml::encode(&Yaml::Hash(top_entries))
}

pub(super) fn extract_ratings_from_yaml(raw: Option<&str>) -> Vec<(String, Option<i64>, Option<f64>)> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return vec![];
    };
    let Ok(parsed) = yaml::decode(s) else {
        return vec![];
    };
    let val = yaml_to_json(&parsed);
    let Some(arr) = val.as_array() else {
        return vec![];
    };
    arr.iter()
        .filter_map(|item| {
            let m = item.as_object()?;
            let cid = m
                .get("criterion_id")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_default();
            let lo_id = m.get("learning_outcome_id").and_then(Value::as_i64);
            let pts = m.get("points").and_then(Value::as_f64);
            Some((cid, lo_id, pts))
        })
        .collect()
}

fn extract_outcome_ids_from_yaml(raw: &str) -> Vec<i64> {
    unique_i64s(
        extract_ratings_from_yaml(Some(raw))
            .into_iter()
            .filter_map(|(_, lo_id, _)| lo_id),
    )
}

pub(crate) fn parse_outcome_scoring(raw: Option<&str>) -> (Option<f64>, Option<f64>) {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return (None, None);
    };
    let Ok(parsed) = yaml::decode(s) else {
        return (None, None);
    };
    let val = yaml_to_json(&parsed);
    let rc = val.get("rubric_criterion").and_then(Value::as_object);
    let Some(rc) = rc else {
        return (None, None);
    };
    let pp = rc
        .get("points_possible")
        .or_else(|| rc.get("points"))
        .and_then(Value::as_f64);
    let mp = rc.get("mastery_points").and_then(Value::as_f64);
    (pp, mp)
}

pub(crate) fn calculate_outcome_percent(
    score: Option<f64>,
    possible: Option<f64>,
    alignment_mastery: Option<f64>,
    outcome_points_possible: Option<f64>,
    outcome_mastery_points: Option<f64>,
    proficiency_scoring: Option<(f64, f64)>,
) -> Option<f64> {
    let sc = score?;
    let parent_mastery = match proficiency_scoring {
        Some((pp, mp)) if pp > 0.0 && mp > 0.0 => Some(mp / pp),
        Some(_) => None,
        None => match (outcome_mastery_points, outcome_points_possible) {
            (Some(mp), Some(pp)) if mp > 0.0 && pp > 0.0 => Some(mp / pp),
            _ => None,
        },
    };
    let scale_data = match (parent_mastery, alignment_mastery) {
        (Some(pm), Some(am)) if pm > 0.0 && am > 0.0 => Some((pm / am, am)),
        _ => None,
    };
    let fallback_pct = || {
        if let Some((pp, _)) = proficiency_scoring.filter(|&(pp, _)| pp > 0.0) {
            Some(sc / pp)
        } else if let Some(mp) = outcome_mastery_points.filter(|&m| m > 0.0) {
            Some(sc / mp)
        } else {
            None
        }
    };
    let pct = if let (Some((scale_percent, align_m)), Some(poss)) = (scale_data, possible) {
        if (scale_percent - 1.0).abs() > f64::EPSILON {
            let scale_points = (poss / scale_percent) - poss;
            let scale_cutoff = poss - (poss * align_m);
            let percent_to_scale = (sc + scale_cutoff) - poss;
            let raw = if percent_to_scale > 0.0 && scale_cutoff > 0.0 {
                let adj = (percent_to_scale / scale_cutoff) * scale_points;
                ((sc + adj) / poss) * scale_percent
            } else {
                (sc / poss) * scale_percent
            };
            Some(ruby_round(raw, 4))
        } else if poss > 0.0 {
            Some(sc / poss)
        } else {
            fallback_pct()
        }
    } else if let Some(poss) = possible.filter(|&p| p > 0.0) {
        Some(sc / poss)
    } else {
        fallback_pct()
    };
    pct.filter(|p| p.is_finite())
}

fn truncate_text(s: &str, max_length: usize) -> String {
    if s.chars().count() <= max_length {
        return s.to_string();
    }
    if max_length <= 3 {
        return s.chars().take(max_length).collect();
    }
    let mut out: String = s.chars().take(max_length - 3).collect();
    out.push_str("...");
    out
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
            selected.push(parse_ver(versions.last().unwrap()));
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
