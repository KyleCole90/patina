//! Moderated & anonymous provisional grades API handlers:
//! - `GET  /api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/status`
//! - `GET  /api/v1/courses/{course_id}/assignments/{assignment_id}/anonymous_provisional_grades/status`
//! - `PUT  /api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/{provisional_grade_id}/select`
//! - `PUT  /api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/bulk_select`
//! - `POST /api/v1/courses/{course_id}/assignments/{assignment_id}/provisional_grades/publish`
//! - `GET  /api/v1/courses/{course_id}/assignments/{assignment_id}/moderated_students`
//! - `POST /api/v1/courses/{course_id}/assignments/{assignment_id}/moderated_students`

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::grade_calculator::{self, RecomputeOptions};
use canvas_db::speedgrader_rows as db;
use canvas_db::submissions_grading;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::{Need, Rows, View};
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, SgPerm, account_service_enabled, anonymize_students, can_be_moderated_grader,
    can_view_other_grader_identities, can_view_student_names, course_grants, course_grants_any,
    grade_as_group, grader_ids_to_anonymous_ids, grades_published, map_by_id, not_found,
    param_i64_list, parse_id_or_404, parse_ruby_time, permits_moderation, provisional_grade_json,
    require_user, unauthorized, unique_i64s, visible_student_enrollments,
};
use super::rubric_assessments::{
    Criterion, OutcomeTracker, OutcomeWrite, extract_ratings_from_yaml, parse_rubric_criteria,
};
use crate::AppState;

/// An outcome-aligned provisional assessment that publishing copies.
struct PublishedOutcomes {
    tracker: OutcomeTracker,
    assoc: db::SgRubricAssociation,
    criteria: Vec<Criterion>,
    ratings: Vec<(String, Option<i64>, Option<f64>)>,
}
use crate::api::{self, Call, Fallback, Page};

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn provisional_status(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        status_action(call, course_id, assignment_id, false)
    })
    .await
}

pub async fn anonymous_provisional_status(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        status_action(call, course_id, assignment_id, true)
    })
    .await
}

pub async fn select_provisional_grade(
    State(app): State<AppState>,
    Path((course_id, assignment_id, pg_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        select_action(call, course_id, assignment_id, pg_id)
    })
    .await
}

/// `POST` with `_method=PUT` (Rack::MethodOverride), as SpeedGrader's
/// jQuery sends it; any other POST is Rails' routing 404.
pub async fn select_provisional_grade_override(
    State(app): State<AppState>,
    Path((course_id, assignment_id, pg_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let header = crate::routes::users::method_override_header(&req);
    api::serve_json(app, req, move |call| async move {
        if !crate::routes::users::post_is_put(&call, header.as_deref()) {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        select_action(call, course_id, assignment_id, pg_id).await
    })
    .await
}

pub async fn bulk_select_provisional_grades(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        bulk_select_action(call, course_id, assignment_id)
    })
    .await
}

pub async fn publish_provisional_grades(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        publish_action(call, course_id, assignment_id)
    })
    .await
}

pub async fn moderation_set_index(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        moderation_index_action(call, course_id, assignment_id)
    })
    .await
}

pub async fn moderation_set_create(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        moderation_create_action(call, course_id, assignment_id)
    })
    .await
}

// ============================================================================
// Shared loader for Course + Assignment
// ============================================================================

async fn load_course_and_assignment(
    call: &Call,
    course_raw: &str,
    assignment_raw: &str,
    active_only: bool,
) -> Result<Result<(db::SgCourse, db::SgAssignment), Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(cid) = parse_id_or_404(course_raw) else {
        return Ok(Err(not_found(call)));
    };
    let Some(aid) = parse_id_or_404(assignment_raw) else {
        return Ok(Err(not_found(call)));
    };
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return Ok(Err(not_found(call)));
    };
    let Some(assignment) = db::assignment_in_course(pool, course.id, aid, active_only).await? else {
        return Ok(Err(not_found(call)));
    };
    Ok(Ok((course, assignment)))
}

// ============================================================================
// provisional_grades#status & anonymous_provisional_grades#status
// ============================================================================

async fn status_action(
    call: Call,
    course_raw: String,
    assignment_raw: String,
    anonymous: bool,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (course, assignment) =
        match load_course_and_assignment(&call, &course_raw, &assignment_raw, true).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();

    // Matches Rails subclass `status`: `params.require(...)` -> 400, then `find_by!` -> 404 BEFORE `super`'s `authorized_action`.
    let submission = if anonymous {
        // `fetch` raises only when the key is absent; `anonymous_id` with no `=` is nil -> `find_by!` 404.
        if !call.params.has("anonymous_id") {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": "anonymous_id is missing" }] }),
            ));
        }
        let anon_id = call.params.get("anonymous_id").unwrap_or("");
        if anon_id.is_empty() {
            return Ok(not_found(&call));
        }
        match db::find_submission_by_anonymous_id(pool, assignment.id, anon_id).await? {
            Some(s) => s,
            None => return Ok(not_found(&call)),
        }
    } else {
        // `fetch` raises only when the key is absent; `student_id` with no `=` is nil -> `find_by!` 404.
        if !call.params.has("student_id") {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": [{ "message": "student_id is missing" }] }),
            ));
        }
        let student_raw = call.params.get("student_id").unwrap_or("");
        let Some(student_id) = parse_id_or_404(student_raw) else {
            return Ok(not_found(&call));
        };
        match db::find_submission_by_user(pool, assignment.id, student_id).await? {
            Some(s) => s,
            None => return Ok(not_found(&call)),
        }
    };

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let can_grade_or_view = perm
        .ask(|p| course_grants_any(p, course.id, me, &["manage_grades", "view_all_grades"]))
        .await?;
    if !can_grade_or_view {
        return Ok(unauthorized(&call));
    }

    if !assignment.moderated_grading {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Assignment does not use moderated grading" }),
        ));
    }
    if grades_published(&assignment) {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Assignment grades have already been published" }),
        ));
    }

    let mod_graders = db::moderation_graders_for_assignment(pool, assignment.id).await?;
    let needs_pg = perm
        .ask(|p| can_be_moderated_grader(p, &assignment, me, &mod_graders))
        .await?;

    let mut out = Map::new();
    out.insert("needs_provisional_grade".into(), json!(needs_pg));

    let Some(last_updated_raw) = call.params.get("last_updated_at").filter(|s| !s.trim().is_empty())
    else {
        return Ok(call.json(Value::Object(out)));
    };
    let last_updated_sec = parse_ruby_time(last_updated_raw)
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0);
    let sub_updated_sec = submission
        .updated_at
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0);
    if sub_updated_sec == last_updated_sec {
        return Ok(call.json(Value::Object(out)));
    }

    let can_moderate = perm.ask(|p| permits_moderation(p, &assignment, me)).await?;
    if !can_moderate {
        return Ok(unauthorized(&call));
    }

    let selection = db::selection_for_student(pool, assignment.id, submission.user_id).await?;
    let pgs = db::provisional_grades_for_submission(pool, submission.id).await?;
    let all_comments = db::all_comments_for_submissions(pool, &[submission.id]).await?;
    let anon_students_flag = anonymize_students(pool, &assignment).await?;
    let grader_anon_map = grader_ids_to_anonymous_ids(&mod_graders);

    let include_scorer_names = perm
        .ask(|p| can_view_other_grader_identities(p, &assignment, me))
        .await?;
    let avatars_enabled =
        account_service_enabled(pool, course.account_id, "avatars").await? && !grade_as_group(&assignment);

    let mut ras_by_pg: HashMap<i64, Vec<db::SgRubricAssessment>> = HashMap::new();
    let mut user_ids: Vec<i64> = vec![submission.user_id, me];
    for pg in &pgs {
        user_ids.push(pg.scorer_id);
        if include_scorer_names {
            let ras = db::rubric_assessments_for_provisional_grade(pool, pg.id).await?;
            for ra in &ras {
                user_ids.push(ra.assessor_id);
            }
            ras_by_pg.insert(pg.id, ras);
        }
    }
    for c in &all_comments {
        if let Some(aid) = c.author_id {
            user_ids.push(aid);
        }
    }
    let users_by_id = map_by_id(db::users_by_ids(pool, &unique_i64s(user_ids)).await?, |u| u.id);

    let mut student_ids_to_anon: HashMap<i64, Option<String>> = HashMap::new();
    student_ids_to_anon.insert(submission.user_id, submission.anonymous_id.clone());

    let enc_key = call
        .ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .unwrap_or("");

    let mut pg_list: Vec<Value> = Vec::new();
    let mut final_pg_val: Option<Value> = None;

    perm.ask(|p| {
        for pg in &pgs {
            let pg_comments: Vec<&db::SgCommentRow> = all_comments
                .iter()
                .filter(|c| c.provisional_grade_id == Some(pg.id) || c.provisional_grade_id.is_none())
                .collect();
            let pg_ras = ras_by_pg.get(&pg.id).map(Vec::as_slice).unwrap_or(&[]);
            let mut pg_obj = provisional_grade_json(
                p,
                &call.origin,
                &assignment,
                &submission,
                pg,
                me,
                avatars_enabled,
                anon_students_flag,
                enc_key,
                &pg_comments,
                pg_ras,
                &student_ids_to_anon,
                &grader_anon_map,
                &users_by_id,
            );
            let selected = selection
                .as_ref()
                .is_some_and(|sel| sel.selected_provisional_grade_id == Some(pg.id));
            let readonly = !pg.r#final && pg.scorer_id != me;
            pg_obj.insert("selected".into(), json!(selected));
            pg_obj.insert("readonly".into(), json!(readonly));
            if include_scorer_names {
                let scorer_name = users_by_id
                    .get(&pg.scorer_id)
                    .and_then(|u| u.name.as_deref());
                pg_obj.insert("scorer_name".into(), json!(scorer_name));
            }
            if pg.r#final {
                final_pg_val = Some(Value::Object(pg_obj));
            } else {
                pg_list.push(Value::Object(pg_obj));
            }
        }
    })
    .await?;

    out.insert("provisional_grades".into(), Value::Array(pg_list));
    if let Some(fval) = final_pg_val {
        out.insert("final_provisional_grade".into(), fval);
    }
    Ok(call.json(Value::Object(out)))
}

// ============================================================================
// provisional_grades#select
// ============================================================================

async fn select_action(
    call: Call,
    course_raw: String,
    assignment_raw: String,
    pg_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (course, assignment) =
        match load_course_and_assignment(&call, &course_raw, &assignment_raw, true).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let can_mod = perm.ask(|p| permits_moderation(p, &assignment, me)).await?;
    if !can_mod {
        return Ok(unauthorized(&call));
    }

    let Some(pg_id) = parse_id_or_404(&pg_raw) else {
        return Ok(not_found(&call));
    };
    let Some(pg) = db::find_provisional_grade_in_assignment(pool, assignment.id, pg_id).await?
    else {
        return Ok(not_found(&call));
    };
    let Some(submission) = db::find_submission_by_id(pool, pg.submission_id).await? else {
        return Ok(not_found(&call));
    };
    let Some(selection) = db::selection_for_student(pool, assignment.id, submission.user_id).await?
    else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "student not in moderation set" }),
        ));
    };

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await?;
    db::update_selection_grade(&mut *tx, selection.id, pg.id, now).await?;
    let payload = json!({ "id": pg.id, "student_id": selection.student_id }).to_string();
    db::create_moderation_event(
        &mut *tx,
        assignment.id,
        Some(submission.id),
        me,
        "provisional_grade_selected",
        &payload,
        now,
    )
    .await?;
    db::touch_submissions(&mut *tx, &[submission.id], now).await?;
    tx.commit().await?;

    let anon_flag = anonymize_students(pool, &assignment).await?;
    let can_see_names = perm
        .ask(|p| can_view_student_names(p, &assignment, me, anon_flag))
        .await?;

    let mut out = Map::new();
    out.insert("assignment_id".into(), json!(assignment.id));
    if can_see_names {
        out.insert("student_id".into(), json!(selection.student_id));
        out.insert("selected_provisional_grade_id".into(), json!(pg.id));
    } else {
        out.insert("selected_provisional_grade_id".into(), json!(pg.id));
        out.insert("anonymous_id".into(), json!(submission.anonymous_id));
    }
    Ok(call.json(Value::Object(out)))
}

// ============================================================================
// provisional_grades#bulk_select
// ============================================================================

async fn bulk_select_action(
    call: Call,
    course_raw: String,
    assignment_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (course, assignment) =
        match load_course_and_assignment(&call, &course_raw, &assignment_raw, true).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let can_mod = perm.ask(|p| permits_moderation(p, &assignment, me)).await?;
    if !can_mod {
        return Ok(unauthorized(&call));
    }

    let raw_ids = param_i64_list(&call.params, "provisional_grade_ids");
    if raw_ids.is_empty() {
        return Ok(call.json(Value::Array(vec![])));
    }
    let pgs = db::provisional_grades_by_ids_for_assignment(pool, assignment.id, &raw_ids).await?;
    let pgs_by_id = map_by_id(pgs, |g| g.id);

    let sub_ids = unique_i64s(pgs_by_id.values().map(|g| g.submission_id));
    let subs = db::submissions_by_ids(pool, &sub_ids).await?;
    let subs_by_id = map_by_id(subs, |s| s.id);

    let student_ids = unique_i64s(subs_by_id.values().map(|s| s.user_id));
    let selections = db::selections_for_students(pool, assignment.id, &student_ids).await?;
    let selections_by_student = map_by_id(selections, |s| s.student_id);

    // Preserve insertion order of first occurrence per student, updating value if later ID appears
    // (matches Ruby Hash `map[student_id] = ...`).
    let mut ordered_students: Vec<i64> = Vec::new();
    let mut chosen_by_student: HashMap<i64, (i64, &db::ModerationSelectionRow, &db::SgSubmission)> =
        HashMap::new();
    for pg_id in raw_ids {
        let Some(pg) = pgs_by_id.get(&pg_id) else {
            continue;
        };
        let Some(sub) = subs_by_id.get(&pg.submission_id) else {
            continue;
        };
        let Some(sel) = selections_by_student.get(&sub.user_id) else {
            return Err(Fallback("bulk_select student missing moderation selection"));
        };
        if !chosen_by_student.contains_key(&sub.user_id) {
            ordered_students.push(sub.user_id);
        }
        chosen_by_student.insert(sub.user_id, (pg.id, sel, sub));
    }

    let anon_flag = anonymize_students(pool, &assignment).await?;
    let can_see_names = perm
        .ask(|p| can_view_student_names(p, &assignment, me, anon_flag))
        .await?;

    let now = call.ctx.clock.now_naive();
    let mut changed_submission_ids: Vec<i64> = Vec::new();
    let mut out_items: Vec<Value> = Vec::new();

    let mut tx = pool.begin().await?;
    for student_id in ordered_students {
        let (pg_id, sel, sub) = chosen_by_student[&student_id];
        if sel.selected_provisional_grade_id == Some(pg_id) {
            continue;
        }
        db::update_selection_grade(&mut *tx, sel.id, pg_id, now).await?;
        let payload = json!({ "id": pg_id, "student_id": sel.student_id }).to_string();
        db::create_moderation_event(
            &mut *tx,
            assignment.id,
            Some(sub.id),
            me,
            "provisional_grade_selected",
            &payload,
            now,
        )
        .await?;
        changed_submission_ids.push(sub.id);

        let mut item = Map::new();
        item.insert("assignment_id".into(), json!(assignment.id));
        if can_see_names {
            item.insert("student_id".into(), json!(sel.student_id));
            item.insert("selected_provisional_grade_id".into(), json!(pg_id));
        } else {
            item.insert("selected_provisional_grade_id".into(), json!(pg_id));
            item.insert("anonymous_id".into(), json!(sub.anonymous_id));
        }
        out_items.push(Value::Object(item));
    }
    if !changed_submission_ids.is_empty() {
        db::touch_submissions(&mut *tx, &changed_submission_ids, now).await?;
    }
    tx.commit().await?;

    Ok(call.json(Value::Array(out_items)))
}

// ============================================================================
// provisional_grades#publish
// ============================================================================

async fn publish_action(
    call: Call,
    course_raw: String,
    assignment_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (course, assignment) =
        match load_course_and_assignment(&call, &course_raw, &assignment_raw, true).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let authorized = perm
        .ask(|p| course_grants(p, course.id, me, "manage_grades") && permits_moderation(p, &assignment, me))
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    if !assignment.moderated_grading {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Assignment does not use moderated grading" }),
        ));
    }
    if grades_published(&assignment) {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Assignment grades have already been published" }),
        ));
    }

    let submissions = db::submissions_for_assignment(pool, assignment.id).await?;
    let all_pgs = db::provisional_grades_for_assignment(pool, assignment.id).await?;
    let mut pgs_by_sub: HashMap<i64, Vec<&db::ProvisionalGradeRow>> = HashMap::new();
    for pg in &all_pgs {
        pgs_by_sub.entry(pg.submission_id).or_default().push(pg);
    }
    let selections = db::selections_for_assignment(pool, assignment.id).await?;
    let selections_by_student = map_by_id(selections, |s| s.student_id);

    // `@context.students_visible_to(@current_user, include: :inactive).pluck(:id)`
    let is_account_admin = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| super::common::course_account_membership_allows(p, c, UserId(me), None))
        })
        .await?;
    let student_enrolls =
        visible_student_enrollments(pool, is_account_admin, course.id, me, true, false).await?;
    let visible_student_ids: HashSet<i64> = student_enrolls.iter().map(|e| e.user_id).collect();

    let mut graded_submissions: Vec<&db::SgSubmission> = Vec::new();
    for sub in &submissions {
        let has_pgs = pgs_by_sub.get(&sub.id).is_some_and(|v| !v.is_empty());
        if has_pgs && visible_student_ids.contains(&sub.user_id) {
            graded_submissions.push(sub);
        }
    }

    // Validate every graded submission has a resolvable provisional grade before any write!
    let mut grades_to_publish: Vec<&db::ProvisionalGradeRow> = Vec::new();
    for sub in &graded_submissions {
        let sub_pgs = pgs_by_sub.get(&sub.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut selected: Option<&db::ProvisionalGradeRow> = None;
        if let Some(sel) = selections_by_student.get(&sub.user_id) {
            if let Some(sel_id) = sel.selected_provisional_grade_id {
                selected = sub_pgs.iter().copied().find(|pg| pg.id == sel_id);
            }
        }
        if selected.is_none() {
            let graded_pgs: Vec<&db::ProvisionalGradeRow> =
                sub_pgs.iter().copied().filter(|pg| pg.graded_at.is_some()).collect();
            if graded_pgs.len() == 1 {
                selected = Some(graded_pgs[0]);
            }
        }
        if selected.is_none() && !sub_pgs.iter().any(|pg| pg.graded_at.is_some()) {
            selected = sub_pgs.iter().copied().find(|pg| pg.graded_at.is_none());
        }
        match selected {
            Some(pg) => grades_to_publish.push(pg),
            None => {
                return Ok(call.enc.render(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    json!({ "message": "All submissions must have a selected grade" }),
                ));
            }
        }
    }

    let now = call.ctx.clock.now_naive();

    if !grades_to_publish.is_empty() {
        // Pre-write guards before any DB mutation
        if db::has_complex_grade_side_effects(pool, assignment.id).await?
            || db::any_notifications_exist(pool).await?
            || db::has_late_policy_for_course(pool, course.id).await?
        {
            return Err(Fallback("provisional_grades#publish complex side effects"));
        }
        let audit_part = canvas_db::auditors::partition("auditor_grade_change_records", now);
        let mut conn = pool.acquire().await.map_err(canvas_db::Error::from)?;
        let has_part = canvas_db::auditors::partition_exists(&mut conn, &audit_part)
            .await
            .map_err(canvas_db::Error::from)?;
        drop(conn);
        if !has_part {
            return Err(Fallback("provisional_grades#publish missing audit partition"));
        }
        for sub in &graded_submissions {
            if sub.quiz_submission_id.is_some()
                || (sub.group_id.is_some()
                    && !assignment.grade_group_students_individually.unwrap_or(false))
            {
                return Err(Fallback("provisional_grades#publish complex submission"));
            }
        }
        // `track_outcomes` on each published assessment: plan before writing
        let mut outcome_plans: HashMap<i64, PublishedOutcomes> = HashMap::new();
        for (sub, pg) in graded_submissions.iter().zip(grades_to_publish.iter()) {
            for ra in db::rubric_assessments_for_provisional_grade(pool, pg.id).await? {
                let ratings = extract_ratings_from_yaml(ra.data.as_deref());
                let lo_ids = unique_i64s(ratings.iter().filter_map(|(_, lo, _)| *lo));
                if lo_ids.is_empty()
                    || matches!(ra.assessment_type.as_str(), "peer_review" | "self_assessment")
                {
                    continue;
                }
                let Some(assoc_id) = ra.rubric_association_id else { continue };
                let Some(assoc) = db::find_rubric_association_in_course(pool, course.id, assoc_id)
                    .await?
                    .filter(|a| a.workflow_state == "active")
                else {
                    continue;
                };
                if assoc.association_type != "Assignment" {
                    return Err(Fallback("provisional_grades#publish rubric outcome tracking"));
                }
                let Some(rubric) = db::find_rubric(pool, assoc.rubric_id).await? else {
                    continue;
                };
                let criteria = parse_rubric_criteria(rubric.data.as_deref())?;
                let tracker = OutcomeTracker::plan(
                    pool,
                    &perm,
                    &course,
                    assoc.association_id,
                    assoc.id,
                    &lo_ids,
                    sub.user_id,
                    sub.attempt.unwrap_or(1),
                )
                .await?;
                outcome_plans.insert(ra.id, PublishedOutcomes { tracker, assoc, criteria, ratings });
            }
        }

        // Publish each selected provisional grade (`ProvisionalGrade#publish!(skip_grade_calc: true)`)
        let mut graded_user_ids: Vec<i64> = Vec::with_capacity(graded_submissions.len());
        for (sub, pg) in graded_submissions.iter().zip(grades_to_publish.iter()) {
            graded_user_ids.push(sub.user_id);
            let previously_graded = sub.grade.is_some() || sub.excused.unwrap_or(false);
            let wf_state = if (pg.score.is_some() && pg.grade.is_some())
                || sub.excused.unwrap_or(false)
            {
                "graded"
            } else if pg.score.is_none() && sub.attempt.unwrap_or(0) == 0 {
                "unsubmitted"
            } else {
                sub.workflow_state.as_str()
            };

            db::apply_provisional_grade_to_submission(
                pool,
                sub.id,
                pg.grade.as_deref(),
                pg.score,
                pg.graded_anonymously,
                pg.scorer_id,
                wf_state,
                now,
            )
            .await?;

            let ver_num = if let Some(full) =
                submissions_grading::load_submission_by_id(pool, sub.id).await?
            {
                let yaml_body = full.to_version_yaml();
                if previously_graded {
                    db::insert_submission_version(pool, sub.id, &yaml_body, now).await?
                } else {
                    let cur = db::max_submission_version_number(pool, sub.id).await?;
                    if cur == 0 {
                        db::insert_submission_version(pool, sub.id, &yaml_body, now).await?
                    } else {
                        cur
                    }
                }
            } else {
                db::max_submission_version_number(pool, sub.id).await?
            };

            if pg.score.is_some() || sub.excused.unwrap_or(false) {
                let uuid = random_uuid_v4();
                db::insert_grade_change_record(
                    pool,
                    &uuid,
                    course.account_id,
                    course.root_account_id,
                    assignment.id,
                    course.id,
                    sub.user_id,
                    sub.id,
                    ver_num,
                    Some(pg.scorer_id),
                    pg.graded_anonymously.unwrap_or(false),
                    sub.grade.as_deref(),
                    pg.grade.as_deref(),
                    sub.score,
                    pg.score,
                    sub.excused.unwrap_or(false),
                    sub.excused.unwrap_or(false),
                    assignment.points_possible,
                    sub.grading_period_id,
                    now,
                )
                .await?;
            }

            db::publish_provisional_comments(pool, pg.id, now).await?;
            let published =
                db::publish_provisional_rubric_assessments(pool, pg.id, sub.id, sub.user_id, now)
                    .await?;
            for ra in published {
                let Some(plan) = outcome_plans.get_mut(&ra.provisional_id) else { continue };
                plan.tracker
                    .write(
                        pool,
                        &OutcomeWrite {
                            assoc: &plan.assoc,
                            criteria: &plan.criteria,
                            ratings: &plan.ratings,
                            user_id: sub.user_id,
                            artifact_id: ra.id,
                            attempt: sub.attempt.unwrap_or(1),
                            submitted_at: sub.submitted_at,
                            hide_points: ra.hide_points,
                            root_account_id: plan
                                .assoc
                                .root_account_id
                                .unwrap_or(course.root_account_id),
                            now,
                        },
                    )
                    .await?;
            }
        }

        // `@context.recompute_student_scores(graded_users_ids)` (`delay_if_production`)
        if call.ctx.app.test_mode {
            grade_calculator::recompute_final_score(
                pool,
                &graded_user_ids,
                course.id,
                now,
                RecomputeOptions::default(),
            )
            .await?;
        } else {
            let default_shard = canvas_db::default_shard_id(pool).await?;
            let shard_id = canvas_jobs::ruby::shard_id_from_default(default_shard);
            let (job, opts) = canvas_jobs::ruby::course_recompute_student_scores(
                course.id,
                course.id,
                Some(graded_user_ids),
                None,
                true,
                shard_id,
            );
            let mut conn = pool.acquire().await.map_err(canvas_db::Error::from)?;
            canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    // Mark assignment grades published & record `grades_posted` audit event
    db::mark_assignment_grades_published(pool, assignment.id, now).await?;
    let payload = json!({
        "grades_published_at": [Value::Null, crate::api::json::time(now.and_utc())]
    })
    .to_string();
    db::create_moderation_event(
        pool,
        assignment.id,
        None,
        me,
        "grades_posted",
        &payload,
        now,
    )
    .await?;
    Ok(call.json(json!({ "message": "OK" })))
}

fn random_uuid_v4() -> String {
    let mut b = super::super::auth::crypto::random_bytes::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

// ============================================================================
// moderation_set#index & moderation_set#create
// ============================================================================

async fn moderation_index_action(
    call: Call,
    course_raw: String,
    assignment_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (course, assignment) =
        match load_course_and_assignment(&call, &course_raw, &assignment_raw, false).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let can_mod = perm.ask(|p| permits_moderation(p, &assignment, me)).await?;
    if !can_mod {
        return Ok(unauthorized(&call));
    }

    let selections = db::selections_for_assignment(pool, assignment.id).await?;
    let mut student_ids = unique_i64s(selections.iter().map(|s| s.student_id));
    student_ids.sort_unstable();

    let page = Page::from_params(&call.params, student_ids.len())
        .ok_or(Fallback("invalid pagination page"))?;
    let slice: Vec<i64> = page.slice(&student_ids).to_vec();

    let users_json = serialize_users(&call, course.id, me, &slice).await?;
    let base_url = format!(
        "{}/api/v1/courses/{}/assignments/{}/moderated_students",
        call.origin, course.id, assignment.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(users_json)), &link))
}

async fn moderation_create_action(
    call: Call,
    course_raw: String,
    assignment_raw: String,
) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (course, assignment) =
        match load_course_and_assignment(&call, &course_raw, &assignment_raw, false).await? {
            Ok(pair) => pair,
            Err(res) => return Ok(res),
        };
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = SgPerm::load(&call, &scope).await?;
    let can_mod = perm.ask(|p| permits_moderation(p, &assignment, me)).await?;
    if !can_mod {
        return Ok(unauthorized(&call));
    }

    let raw_ids = param_i64_list(&call.params, "student_ids");
    if raw_ids.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, Value::Array(vec![])));
    }

    let is_account_admin = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(course.id))
                .is_some_and(|c| super::common::course_account_membership_allows(p, c, UserId(me), None))
        })
        .await?;
    let student_enrolls =
        visible_student_enrollments(pool, is_account_admin, course.id, me, true, false).await?;
    let visible_set: HashSet<i64> = student_enrolls.iter().map(|e| e.user_id).collect();
    let requested_set: HashSet<i64> = raw_ids.iter().copied().collect();

    let existing_selections = db::selections_for_assignment(pool, assignment.id).await?;
    let existing_set: HashSet<i64> = existing_selections.iter().map(|s| s.student_id).collect();

    let now = call.ctx.clock.now_naive();
    let new_ids: Vec<i64> = unique_i64s(
        requested_set
            .iter()
            .copied()
            .filter(|id| visible_set.contains(id) && !existing_set.contains(id)),
    );
    for student_id in new_ids {
        db::create_selection(pool, assignment.id, student_id, now).await?;
    }

    let matched_ids: Vec<i64> = unique_i64s(
        requested_set
            .into_iter()
            .filter(|id| visible_set.contains(id)),
    );
    let users_json = serialize_users(&call, course.id, me, &matched_ids).await.map_err(Fallback::after_write)?;
    Ok(call.json(Value::Array(users_json)))
}

async fn serialize_users(
    call: &Call,
    course_id: i64,
    viewer_id: i64,
    user_ids: &[i64],
) -> Result<Vec<Value>, Fallback> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let need = Need {
        course: Some(course_id),
        users: user_ids.to_vec(),
        viewer: Some(viewer_id),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, domain_root).await?;
    let scope = rows.policy_scope(Some(viewer_id), domain_root);
    let mut perm = SgPerm::load(call, &scope).await?;
    let origin = call.origin.as_str();
    let results = perm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer: Some(viewer_id),
                domain_root,
                origin,
            };
            let mut out = Vec::with_capacity(user_ids.len());
            for &uid in user_ids {
                if !rows.users.contains_key(&uid) {
                    continue;
                }
                match v.user_json(&canvas_serializers::user::UserArgs {
                    user: uid,
                    includes: &[],
                    course: Some(course_id),
                    enrollments: None,
                    excludes: &[],
                }) {
                    Ok(obj) => out.push(Value::Object(obj)),
                    Err(e) => return Err(Fallback(e.0)),
                }
            }
            Ok(out)
        })
        .await?;
    results
}
