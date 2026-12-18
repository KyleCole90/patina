//! `Quizzes::QuizGroupsController` (`index`, `show`, `create`, `update`,
//! `destroy`, `reorder`) and `Quizzes::QuizQuestionsController` (`index`,
//! `show`, `destroy`).
//!
//! Security: `quiz_questions#index` and `#show` require `:update` on the quiz
//! (or `:read` on the submission with `results_visible?` for submission-scoped
//! index), and strictly censor answer weights/correct answers whenever the
//! caller lacks `:update`.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array,
    unauthorized,
};
use super::common::{rewrite_question_html, 
    decode_yaml_json, eval_course_perms, eval_quiz_rights, load_course_perm,
    load_observer_context, load_quiz_submission_for_attempt, parse_id,
    quiz_submission_grants_right, quiz_visible_to_user, serialize_question_json,
    serialize_quiz_group_json, site_admin_feature_enabled,
};
use super::quizzes_api::parse_reorder_items;
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

// ============================================================================
// Quiz Groups
// ============================================================================

pub async fn groups_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        groups_index_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn groups_show(
    State(app): State<AppState>,
    Path((course_id, quiz_id, group_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        groups_show_action(call, course_id, quiz_id, group_id, lang)
    })
    .await
}

pub async fn groups_create(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        groups_create_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn groups_update(
    State(app): State<AppState>,
    Path((course_id, quiz_id, group_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        groups_update_action(call, course_id, quiz_id, group_id, lang)
    })
    .await
}

pub async fn groups_destroy(
    State(app): State<AppState>,
    Path((course_id, quiz_id, group_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        groups_destroy_action(call, course_id, quiz_id, group_id, lang)
    })
    .await
}

/// Web `POST /courses/:id/quizzes/:id/groups/:id`: Rack's `_method`
/// override routes it to `update` or `destroy`, like the web `PUT`.
pub async fn groups_post_item(
    State(app): State<AppState>,
    Path((course_id, quiz_id, group_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    // Rack::MethodOverride reads `_method` only from a form body
    let form = req
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.starts_with("application/x-www-form-urlencoded") || ct.starts_with("multipart/form-data")
        });
    api::serve_json(app, req, move |call| async move {
        if !form {
            return Err(Fallback::NO_ROUTE);
        }
        let method = call.params.get("_method").unwrap_or("").to_ascii_lowercase();
        match method.as_str() {
            "put" | "patch" => groups_update_action(call, course_id, quiz_id, group_id, lang).await,
            "delete" => groups_destroy_action(call, course_id, quiz_id, group_id, lang).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

pub async fn groups_reorder(
    State(app): State<AppState>,
    Path((course_id, quiz_id, group_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        groups_reorder_action(call, course_id, quiz_id, group_id, lang)
    })
    .await
}

async fn groups_index_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.read {
        return Ok(unauthorized(&call));
    }

    let groups = qdb::list_quiz_groups(pool, quiz.id).await?;
    let out: Vec<Value> = groups.iter().map(serialize_quiz_group_json).collect();
    Ok(call.json(json!({ "quiz_groups": out })))
}

async fn groups_show_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_group_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(group_id) = parse_id(&raw_group_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, me).await?;
    load_observer_context(pool, course.id, me, &mut cp).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = if let Some(uid) = me {
        qdb::user_student_section_ids(pool, course.id, uid).await?
    } else {
        Vec::new()
    };
    let visible = quiz_visible_to_user(pool, &quiz, &cp, me, &q_ovs, &ov_students, &student_secs).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, visible, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.read {
        return Ok(unauthorized(&call));
    }

    let Some(group) = qdb::find_quiz_group(pool, quiz.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(serialize_quiz_group_json(&group)))
}

struct GroupFields {
    name: Option<Option<String>>,
    pick_count_raw: Option<String>,
    question_points_raw: Option<String>,
    bank_id_raw: Option<String>,
}

fn extract_group_params(call: &Call) -> Result<GroupFields, Fallback> {
    let arr = match call.params.value("quiz_groups") {
        Some(Param::List(arr)) => arr,
        None | Some(Param::Null) => return Err(Fallback::nil_method("[]")),
        Some(Param::Str(s)) => {
            return if s.is_empty() {
                Err(Fallback::nil_method("permit"))
            } else {
                Err(Fallback::no_method_on("permit", &Param::Str(String::new())))
            };
        }
        Some(Param::Hash(h)) => match h.get("0") {
            Some(Param::Hash(obj)) => {
                let get_str = |k: &str| obj.get(k).and_then(Param::text).map(str::to_string);
                let name = if obj.contains_key("name") { Some(get_str("name")) } else { None };
                return Ok(GroupFields {
                    name,
                    pick_count_raw: get_str("pick_count"),
                    question_points_raw: get_str("question_points"),
                    bank_id_raw: get_str("assessment_question_bank_id"),
                });
            }
            Some(other) => return Err(Fallback::no_method_on("permit", other)),
            None => return Err(Fallback::nil_method("permit")),
        },
        Some(other) => return Err(Fallback::no_method_on("[]", other)),
    };
    let obj = match arr.first() {
        Some(Param::Hash(obj)) => obj,
        None => return Err(Fallback::nil_method("permit")),
        Some(other) => return Err(Fallback::no_method_on("permit", other)),
    };
    let get_str = |k: &str| -> Option<String> {
        obj.get(k).and_then(Param::text).map(str::to_string)
    };
    let name = if obj.contains_key("name") {
        Some(get_str("name"))
    } else {
        None
    };
    Ok(GroupFields {
        name,
        pick_count_raw: get_str("pick_count"),
        question_points_raw: get_str("question_points"),
        bank_id_raw: get_str("assessment_question_bank_id"),
    })
}

fn validate_group_fields(
    name: Option<&str>,
    pick_count_raw: Option<&str>,
    question_points_raw: Option<&str>,
    default_pick_count: i32,
) -> Result<(Option<i32>, Option<f64>), Map<String, Value>> {
    let mut errs = Map::new();
    if let Some(n) = name {
        if n.chars().count() > 255 {
            errs.insert(
                "name".into(),
                Value::String("is too long (maximum is 255 characters)".into()),
            );
        }
    }
    let pick_count = match pick_count_raw {
        None => Some(default_pick_count),
        Some(s) if s.trim().is_empty() => Some(default_pick_count),
        Some(s) => match s.trim().parse::<f64>() {
            Ok(f) if f.is_finite() => Some(f as i32),
            _ => {
                errs.insert("pick_count".into(), Value::String("is not a number".into()));
                None
            }
        },
    };
    let question_points = match question_points_raw {
        None => None,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => match s.trim().parse::<f64>() {
            Ok(f) if f.is_finite() => Some(f),
            _ => {
                errs.insert(
                    "question_points".into(),
                    Value::String("is not a number".into()),
                );
                None
            }
        },
    };
    if errs.is_empty() {
        Ok((pick_count, question_points))
    } else {
        Err(errs)
    }
}

async fn groups_create_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    // `@quiz.did_edit if @quiz.created?`, before the group is built
    if quiz.workflow_state == "created" {
        let now = call.ctx.clock.now_naive();
        let first_edit = super::questions_crud::FirstEdit::plan(&call, course.id, &quiz).await?;
        let quiz_before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
        let (_, points, count) = super::classic_writes::build_quiz_data_for_publish(pool, &quiz, now).await?;
        let no_entries = qdb::list_active_quiz_questions(pool, quiz.id).await?.is_empty()
            && qdb::list_quiz_groups(pool, quiz.id).await?.is_empty();
        let points = if quiz.is_survey() {
            quiz.points_possible
        } else if no_entries {
            first_edit.points_without_entries(pool, &quiz).await?
        } else {
            points
        };
        first_edit.did_edit(&call, course.id, course.root_account_id, &quiz, &quiz_before, points, count, me, now).await?;
    }

    let fields = extract_group_params(&call)?;
    let bank_id = match fields.bank_id_raw.as_deref().filter(|s| !s.trim().is_empty()) {
        None => None,
        Some(raw_b) => {
            // ApplicationController#find_bank (no block): the course's or the
            // user's bookmarked active bank, readable by the course right or the
            // bookmark; otherwise, with read_question_banks, any bank of the
            // course's account chain.
            if let Ok(bid) = raw_b.trim().parse::<i64>() {
                if let Some((ctx_type, ctx_id, active)) =
                    qdb::find_assessment_question_bank_ctx(pool, bid).await?
                {
                    let can_read_course_banks = perm
                        .ask(|p| {
                            p.grants(
                                &p.facts.courses[&canvas_policy::ids::CourseId(course.id)],
                                me.map(canvas_policy::ids::UserId),
                                "read_question_banks",
                            )
                        })
                        .await?;
                    let bookmarked = match me {
                        Some(uid) => qdb::user_has_bookmarked_bank(pool, bid, uid).await?,
                        None => false,
                    };
                    let course_bank = ctx_type == "Course" && ctx_id == course.id;
                    let readable = if active && (course_bank || bookmarked) {
                        bookmarked || can_read_course_banks
                    } else if can_read_course_banks && ctx_type == "Account" {
                        let chain =
                            qdb::account_chain_for_ip_filters(pool, course.account_id).await?;
                        chain.iter().any(|a| a.id == ctx_id)
                    } else {
                        false
                    };
                    if readable { Some(bid) } else { None }
                } else {
                    None
                }
            } else {
                None
            }
        }
    };

    let name_val = fields.name.flatten();
    let (pick_count, question_points) = match validate_group_fields(
        name_val.as_deref(),
        fields.pick_count_raw.as_deref(),
        fields.question_points_raw.as_deref(),
        0,
    ) {
        Ok(v) => v,
        Err(errs) => {
            return Ok(call
                .enc
                .render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errs })));
        }
    };

    let now = call.ctx.clock.now_naive();
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if name_val.is_some() { mc_changed.push("name"); }
    if pick_count.is_some() { mc_changed.push("pick_count"); }
    if question_points.is_some() { mc_changed.push("question_points"); }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizGroup,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": { "base": msg } }),
        ));
    }
    let pos = qdb::root_entries_max_position(pool, quiz.id).await? + 1;
    let group = qdb::insert_quiz_group(
        pool,
        quiz.id,
        name_val.as_deref(),
        pick_count,
        question_points,
        pos,
        bank_id,
        quiz.root_account_id,
        now,
    )
    .await?;
    qdb::mark_quiz_edited(pool, quiz.id, now).await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizGroup,
        &mc_changed,
        true,
        now,
    )
    .await?;

    Ok(call.enc.render(
        StatusCode::CREATED,
        json!({ "quiz_groups": [serialize_quiz_group_json(&group)] }),
    ))
}

async fn groups_update_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_group_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(group_id) = parse_id(&raw_group_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let Some(existing) = qdb::find_quiz_group(pool, quiz.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // `@quiz.did_edit if @quiz.created?`, before the group is built
    if quiz.workflow_state == "created" {
        let now = call.ctx.clock.now_naive();
        let first_edit = super::questions_crud::FirstEdit::plan(&call, course.id, &quiz).await?;
        let quiz_before = canvas_db::quiz_versions::snapshot(pool, quiz.id).await?;
        let (_, points, count) = super::classic_writes::build_quiz_data_for_publish(pool, &quiz, now).await?;
        let no_entries = qdb::list_active_quiz_questions(pool, quiz.id).await?.is_empty()
            && qdb::list_quiz_groups(pool, quiz.id).await?.is_empty();
        let points = if quiz.is_survey() {
            quiz.points_possible
        } else if no_entries {
            first_edit.points_without_entries(pool, &quiz).await?
        } else {
            points
        };
        first_edit.did_edit(&call, course.id, course.root_account_id, &quiz, &quiz_before, points, count, me, now).await?;
    }

    let fields = extract_group_params(&call)?;
    let new_name = match fields.name {
        Some(n) => n,
        None => existing.name.clone(),
    };
    let default_pc = if let Some(bid) = existing.assessment_question_bank_id {
        let bank_cnt = qdb::count_active_questions_in_bank(pool, bid).await? as i32;
        existing.pick_count.unwrap_or(0).min(bank_cnt)
    } else {
        let q_cnt = qdb::count_active_questions_in_group(pool, existing.id).await? as i32;
        existing.pick_count.unwrap_or(0).min(q_cnt)
    };

    let pc_raw = match &fields.pick_count_raw {
        Some(s) => Some(s.as_str()),
        None => None,
    };
    let qp_raw = match &fields.question_points_raw {
        Some(s) => Some(s.as_str()),
        None => None,
    };
    let (validated_pc, validated_qp) =
        match validate_group_fields(new_name.as_deref(), pc_raw, qp_raw, default_pc) {
            Ok(v) => v,
            Err(errs) => {
                return Ok(call
                    .enc
                    .render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errs })));
            }
        };

    let final_pc = if fields.pick_count_raw.is_some() {
        validated_pc
    } else {
        existing.pick_count.or(Some(default_pc))
    };
    let final_qp = if fields.question_points_raw.is_some() {
        validated_qp
    } else {
        existing.question_points
    };

    let mut mc_changed: Vec<&'static str> = Vec::new();
    if new_name != existing.name { mc_changed.push("name"); }
    if final_pc != existing.pick_count { mc_changed.push("pick_count"); }
    if final_qp != existing.question_points { mc_changed.push("question_points"); }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizGroup,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.enc.render(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": { "base": msg } }),
        ));
    }

    let now = call.ctx.clock.now_naive();
    let updated = qdb::update_quiz_group(
        pool,
        existing.id,
        new_name.as_deref(),
        final_pc,
        final_qp,
        now,
    )
    .await?;
    qdb::mark_quiz_edited(pool, quiz.id, now).await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizGroup,
        &mc_changed,
        false,
        now,
    )
    .await?;

    Ok(call.json(json!({ "quiz_groups": [serialize_quiz_group_json(&updated)] })))
}

async fn groups_destroy_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_group_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(group_id) = parse_id(&raw_group_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }
    let Some(group) = qdb::find_quiz_group(pool, quiz.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let now = call.ctx.clock.now_naive();
    qdb::soft_delete_quiz_questions_in_group(pool, group.id, now).await?;
    qdb::delete_quiz_group(pool, group.id).await?;
    qdb::mark_quiz_edited(pool, quiz.id, now).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn groups_reorder_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_group_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(group_id) = parse_id(&raw_group_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }
    let Some(group) = qdb::find_quiz_group(pool, quiz.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let order_items = parse_reorder_items(&call)?;
    let existing_qs = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let mut q_updates: Vec<(i64, i32)> = Vec::new();
    let mut pos: i32 = 0;
    for (kind, id) in order_items {
        if kind == "question" && existing_qs.iter().any(|q| q.id == id) {
            pos += 1;
            q_updates.push((id, pos));
        }
    }

    qdb::update_quiz_question_positions(pool, &q_updates, Some(group.id)).await?;
    qdb::mark_quiz_edited(pool, quiz.id, call.ctx.clock.now_naive()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ============================================================================
// Quiz Questions (`index`, `show`, `destroy`)
// ============================================================================

pub async fn questions_index(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        questions_index_action(call, course_id, quiz_id, lang)
    })
    .await
}

pub async fn questions_show(
    State(app): State<AppState>,
    Path((course_id, quiz_id, question_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        questions_show_action(call, course_id, quiz_id, question_id, lang)
    })
    .await
}

/// Web `GET /courses/:id/quizzes/:id/questions/:id`: the API action, with
/// the no-store headers Rails sends on this route.
pub async fn web_questions_show(
    state: State<AppState>,
    path: Path<(String, String, String)>,
    req: Request,
) -> Response {
    let mut res = questions_show(state, path, req).await;
    if res.status() == StatusCode::OK {
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    }
    res
}

pub async fn questions_destroy(
    State(app): State<AppState>,
    Path((course_id, quiz_id, question_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        questions_destroy_action(call, course_id, quiz_id, question_id, lang)
    })
    .await
}

async fn questions_index_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let include_aq = includes.iter().any(|i| i == "assessment_question");
    let plain_html = includes.iter().any(|i| i == "plain_html");
    let include_bank_id =
        site_admin_feature_enabled(&call, "ams_add_question_bank_to_quiz_question").await?;

    // Branch 1: submission-scoped question list (`quiz_submission_id` + `quiz_submission_attempt`)
    if let (Some(raw_qsid), Some(raw_att)) = (
        call.params.get("quiz_submission_id").filter(|s| !s.trim().is_empty()),
        call.params.get("quiz_submission_attempt").filter(|s| !s.trim().is_empty()),
    ) {
        let qs = if raw_qsid == "self" {
            let Some(uid) = me else {
                return Ok(call.error(ApiError::NotFound));
            };
            qdb::find_quiz_submission_for_user(pool, quiz.id, uid, false).await?
        } else {
            let Some(qsid) = parse_id(raw_qsid)? else {
                return Ok(call.error(ApiError::NotFound));
            };
            qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false).await?
        };
        let Some(qs) = qs else {
            return Ok(call.error(ApiError::NotFound));
        };

        let now = call.ctx.clock.now_naive();
        let can_read = quiz_submission_grants_right(
            pool, &course, &quiz, &qs, &rights, &cp, me, now, false, "read",
        )
        .await?;
        if !can_read {
            return Ok(unauthorized(&call));
        }

        let requested_attempt = raw_att.trim().parse::<i32>().unwrap_or(-1);
        let qs = if qs.attempt != Some(requested_attempt) {
            match load_quiz_submission_for_attempt(pool, &qs, requested_attempt).await? {
                Some((_, hist_qs)) => hist_qs,
                None => return Ok(call.error(ApiError::NotFound)),
            }
        } else {
            qs
        };

        // Security: check `results_visible?` before exposing submission questions!
        if !rights.review_grades {
            if quiz.one_time_results && qs.has_seen_results.unwrap_or(false) {
                return Ok(call.enc.render(
                    StatusCode::UNAUTHORIZED,
                    json!({ "errors": [{ "message": "Cannot view questions due to quiz settings" }] }),
                ));
            }
            if quiz.hide_results.as_deref() == Some("always") {
                return Ok(call.enc.render(
                    StatusCode::UNAUTHORIZED,
                    json!({ "errors": [{ "message": "Cannot view questions due to quiz settings" }] }),
                ));
            }
            if quiz.hide_results.as_deref() == Some("until_after_last_attempt") {
                let allowed = quiz.allowed_attempts.unwrap_or(1);
                let att = qs.attempt.unwrap_or(0);
                let visible_for_att =
                    allowed < 1 || att > allowed || (qs.is_completed() && att >= allowed);
                if !visible_for_att {
                    return Ok(call.enc.render(
                        StatusCode::UNAUTHORIZED,
                        json!({ "errors": [{ "message": "Cannot view questions due to quiz settings" }] }),
                    ));
                }
            }
        }
        let shuffle = quiz.shuffle_answers && !rights.manage;
        let parsed_qdata = decode_yaml_json(qs.quiz_data.as_deref())?;
        let qdata_arr = parsed_qdata
            .as_ref()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut qdata_by_id: HashMap<i64, Value> = HashMap::new();
        let mut qids: Vec<i64> = Vec::new();
        for item in &qdata_arr {
            if let Some(id) = item.get("id").and_then(Value::as_i64) {
                // a remote quiz's data holds shard-local ids (Switchman's `id`)
                let id = canvas_core::id::GlobalId(qs.id).with_local(id);
                qids.push(id);
                qdata_by_id.insert(id, item.clone());
            }
        }

        let questions = qdb::list_quiz_questions_by_ids(pool, &qids).await?;
        let aq_ids: Vec<i64> = questions
            .iter()
            .filter_map(|q| q.assessment_question_id)
            .collect();
        let bank_map = if include_bank_id {
            qdb::assessment_question_bank_ids(pool, &aq_ids).await?
        } else {
            HashMap::new()
        };

        let aq_map: HashMap<i64, qdb::AssessmentQuestionRow> = if include_aq {
            qdb::find_assessment_questions_by_ids(pool, &aq_ids)
                .await?
                .into_iter()
                .map(|a| (a.id, a))
                .collect()
        } else {
            HashMap::new()
        };

        let Some(page) = Page::from_params(&call.params, questions.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let censored = !rights.update;
        let mut out = Vec::new();
        for q in page.slice(&questions) {
            let bank_id = q
                .assessment_question_id
                .and_then(|aid| bank_map.get(&aid).copied());
            // `questions_json`: each question's HTML through `api_user_content`
            // at `quiz_question_#{id}` unless `plain_html`
            let mut v = serialize_question_json(q, qdata_by_id.get(&q.id), censored, include_bank_id, bank_id)?;
            if !plain_html {
                rewrite_question_html(&call, &mut v, course.id, &format!("quiz_question_{}", q.id)).await?;
            }
            if shuffle {
                super::common::shuffle_question_answers(&mut v);
            }
            if include_aq {
                let aq = q.assessment_question_id.and_then(|id| aq_map.get(&id));
                super::common::attach_assessment_question_json(&call, &mut v, aq, course.id, censored, plain_html).await?;
            }
            out.push(v);
        }

        let base_url = format!(
            "{}/api/v1/courses/{}/quizzes/{}/questions",
            call.origin, crate::shard::to_param(course.id), crate::shard::to_param(quiz.id)
        );
        let link = page.link_header(&base_url, &call.params);
        let res = call.json(Value::Array(out));
        return Ok(api::with_link(res, &link));
    }

    // Branch 2: quiz-level question list — requires `:update`! (Students are refused 403!)
    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let questions = qdb::list_active_quiz_questions(pool, quiz.id).await?;
    let aq_ids: Vec<i64> = questions
        .iter()
        .filter_map(|q| q.assessment_question_id)
        .collect();
    let bank_map = if include_bank_id {
        qdb::assessment_question_bank_ids(pool, &aq_ids).await?
    } else {
        HashMap::new()
    };

    let aq_map: HashMap<i64, qdb::AssessmentQuestionRow> = if include_aq {
        qdb::find_assessment_questions_by_ids(pool, &aq_ids)
            .await?
            .into_iter()
            .map(|a| (a.id, a))
            .collect()
    } else {
        HashMap::new()
    };

    let Some(page) = Page::from_params(&call.params, questions.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let mut out = Vec::new();
    for q in page.slice(&questions) {
        let bank_id = q
            .assessment_question_id
            .and_then(|aid| bank_map.get(&aid).copied());
        let mut v = serialize_question_json(q, None, false, include_bank_id, bank_id)?;
        if !plain_html {
            rewrite_question_html(&call, &mut v, course.id, &format!("quiz_question_{}", q.id)).await?;
        }
        if include_aq {
            let aq = q.assessment_question_id.and_then(|id| aq_map.get(&id));
            super::common::attach_assessment_question_json(&call, &mut v, aq, course.id, false, plain_html).await?;
        }
        out.push(v);
    }

    let base_url = format!(
        "{}/api/v1/courses/{}/quizzes/{}/questions",
        call.origin, crate::shard::to_param(course.id), crate::shard::to_param(quiz.id)
    );
    let link = page.link_header(&base_url, &call.params);
    let res = call.json(Value::Array(out));
    Ok(api::with_link(res, &link))
}

async fn questions_show_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_question_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(question_id) = parse_id(&raw_question_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    // `before_action :require_question` runs before `authorized_action`
    let Some(question) = qdb::find_active_quiz_question(pool, quiz.id, question_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let include_aq = includes.iter().any(|i| i == "assessment_question");
    let plain_html = includes.iter().any(|i| i == "plain_html");
    let include_bank_id =
        site_admin_feature_enabled(&call, "ams_add_question_bank_to_quiz_question").await?;
    let bank_id = if include_bank_id {
        if let Some(aq_id) = question.assessment_question_id {
            qdb::assessment_question_bank_ids(pool, &[aq_id])
                .await?
                .get(&aq_id)
                .copied()
        } else {
            None
        }
    } else {
        None
    };

    // `plain_html` only skips the file-link check; the HTML is rewritten here instead.
    let mut v = serialize_question_json(&question, None, false, include_bank_id, bank_id)?;
    if !plain_html {
        let location = format!("quiz_question_{}", question.id);
        rewrite_question_html(&call, &mut v, course.id, &location).await?;
    }
    if include_aq {
        let aq = match question.assessment_question_id {
            Some(aq_id) => qdb::find_assessment_question(pool, aq_id).await?,
            None => None,
        };
        super::common::attach_assessment_question_json(&call, &mut v, aq.as_ref(), course.id, false, plain_html).await?;
    }
    Ok(call.json(v))
}

pub(super) async fn questions_destroy_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    raw_question_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(resp) = require_user(&call)? {
        return Ok(resp);
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(question_id) = parse_id(&raw_question_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me, true, has_gp, call.ctx.clock.now_naive()).await?;

    if !rights.update {
        return Ok(unauthorized(&call));
    }

    let Some(question) = qdb::find_active_quiz_question(pool, quiz.id, question_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if crate::master_courses::check_child_write_restrictions(
        pool,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizQuestion,
        &["workflow_state"],
    )
    .await?
    .is_some()
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let now = call.ctx.clock.now_naive();
    qdb::soft_delete_quiz_question(pool, question.id, now).await?;
    qdb::mark_quiz_edited(pool, quiz.id, now).await?;
    crate::master_courses::mark_collection_downstream_if_child(
        pool,
        "Quizzes::Quiz",
        quiz.id,
        quiz.migration_id.as_deref(),
        canvas_db::master_courses::RestrictedModel::QuizQuestion,
        &["workflow_state"],
        true,
        now,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
