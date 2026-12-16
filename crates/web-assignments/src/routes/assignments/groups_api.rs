//! `AssignmentGroupsApiController#{show,create,update,destroy}` and
//! `AssignmentGroupsController#reorder`.

pub use canvas_web_core::routes::assignments::groups_api::*;
use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::ProjectionError;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::assignment_group::AssignmentGroupArgs;
use serde_json::{Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::{
    CwPerm, encryption_key, has_str, jwt_encryption_key, param_to_f64, param_to_i32, parse_id,
    singularize_en, strip_json, yaml_encode_param_hash,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

pub async fn show(
    State(app): State<AppState>,
    Path((course, group)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| show_action(call, course, group, lang)).await
}

pub async fn create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| create_action(call, course, lang)).await
}

pub async fn update(
    State(app): State<AppState>,
    Path((course, group)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| update_action(call, course, group, lang)).await
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course, group)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| destroy_action(call, course, group, lang)).await
}

pub async fn reorder(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| reorder_action(call, course, lang)).await
}

pub async fn reorder_assignments(
    State(app): State<AppState>,
    Path((course, group)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| reorder_assignments_action(call, course, group, lang)).await
}

async fn show_action(call: Call, raw_course: String, raw_group: String, lang: Option<String>) -> Outcome {
    let params = &call.params;
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let group_id = parse_id(strip_json(&raw_group), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_group) = store::find_active_assignment_group(pool, course.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (allowed, can_read_all_asgs, can_include_vis, can_manage_grades) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            let allowed = can("read")
                || can("view_all_grades")
                || can("manage_grades")
                || can("manage_assignments_add")
                || can("manage_assignments_edit");
            let read_all = can("manage_grades") || can("read_as_admin") || gran;
            let inc_vis = can("read_as_admin") || can("manage_grades") || gran;
            (allowed, read_all, inc_vis, can("manage_grades"))
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    // `GradingPeriod.for(@context).find_by(id:).assignments(...)`; a missing period
    // is a NoMethodError (500) in Rails
    let gp_filter = match params.get("grading_period_id").filter(|g| !g.is_empty()) {
        None => None,
        Some(raw) => {
            let gp_id = raw.parse::<i64>().map_err(|_| Fallback::nil_method("assignments"))?;
            Some(
                super::period_assignment_ids(pool, course.id, gp_id)
                    .await?
                    .ok_or_else(|| Fallback::nil_method("assignments"))?,
            )
        }
    };

    let mut includes = ruby_array(params, "include").unwrap_or_default();
    if !can_include_vis {
        includes.retain(|x| x != "assignment_visibility");
    }
    let include_assignments = has_str(&includes, "assignments");
    let include_submission = include_assignments && has_str(&includes, "submission");
    let include_visibility = include_assignments && has_str(&includes, "assignment_visibility");

    let candidate_asgs: Vec<adb::CourseAssignmentRef> = if include_assignments {
        let mut list = adb::course_active_assignments(pool, course.id).await?;
        list.retain(|a| {
            if a.assignment_group_id != Some(group_id) {
                return false;
            }
            if gp_filter.as_ref().is_some_and(|ids| !ids.contains(&a.id)) {
                return false;
            }
            if !can_read_all_asgs && a.workflow_state != "published" {
                return false;
            }
            true
        });
        list.sort_by(|a, b| {
            a.title
                .as_deref()
                .unwrap_or("")
                .cmp(b.title.as_deref().unwrap_or(""))
                .then_with(|| a.position.unwrap_or(i32::MAX).cmp(&b.position.unwrap_or(i32::MAX)))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    } else {
        vec![]
    };

    let mut subs_by_asg: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut sub_ids_to_load: Vec<i64> = Vec::new();
    if include_submission && !candidate_asgs.is_empty() {
        if let Some(uid) = me {
            let cand_ids: Vec<i64> = candidate_asgs.iter().map(|a| a.id).collect();
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, &cand_ids, &[uid]).await?;
            for s in subs {
                sub_ids_to_load.push(s.id);
                subs_by_asg.entry(s.assignment_id).or_default().push(s.id);
            }
        }
    }

    let cand_ids: Vec<i64> = candidate_asgs.iter().map(|a| a.id).collect();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: cand_ids,
        assignment_groups: vec![group_id],
        submissions: sub_ids_to_load,
        viewer: me,
        include_needs_grading: include_assignments && can_manage_grades,
        include_visibility,
        include_score_statistics: include_assignments && has_str(&includes, "score_statistics"),
        include_peer_review: include_assignments && has_str(&includes, "peer_review"),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    rows.defer_submissions = include_submission;
    crate::user_content::prerender_assignments(&call, &mut rows, me).await;
    if let Some(d) = rows.discussion_rows.as_deref_mut() {
        crate::user_content::prerender_discussions(&call, d, me).await;
    }
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let files = rows.discussion_files_scope(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load_with_files(&call, &gscope, &cw_scope, files).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let stringify_ids = call.enc.string_ids;

    // Note: in Rails `AssignmentGroupsApiController#show`, `override_dates:` (not
    // `override_assignment_dates:`) is passed to `assignment_group_json`, so
    // `opts[:override_assignment_dates]` always defaults to `true`.
    let mut body = perm
        .project(&call, &mut rows, me, |p, rows| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let enrolled_in_course = me.is_some_and(|uid| {
                p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(course.id)
                        && e.user_id == UserId(uid)
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
            });
            let visible_asgs: Vec<i64> = if !can_read_all_asgs && enrolled_in_course {
                candidate_asgs
                    .iter()
                    .filter(|a| {
                        p.facts.coursework.assignments.get(&a.id).is_some()
                            && av.assignment_visible_to_viewer_with_observed(&rows.assignments[&a.id], me)
                    })
                    .map(|a| a.id)
                    .collect()
            } else {
                candidate_asgs.iter().map(|a| a.id).collect()
            };

            let gj = av.assignment_group_json(&AssignmentGroupArgs {
                group: group_id,
                includes: &includes,
                override_assignment_dates: true,
                exclude_response_fields: &[],
                stringify_json_ids: stringify_ids,
                assignments: &visible_asgs,
                include_overrides: false,
                include_score_statistics: has_str(&includes, "score_statistics"),
                include_assessment_requests: false,
                master_course_status: None,
                submissions: include_submission.then_some(&subs_by_asg),
                observed_users: false,
                empty_visibility_when_everyone: false,
            })?;
            Ok::<Value, ProjectionError>(Value::Object(gj))
        })
        .await?;

    if include_submission {
        super::splice_full_submissions(&call, me, course.id, std::slice::from_mut(&mut body), &subs_by_asg, &includes, &[]).await?;
    }
    super::refresh_legacy_statistics(&call, course.id, course.root_account_id, &rows, std::slice::from_ref(&body)).await?;
    Ok(call.json(body))
}

fn check_integration_data(params: &crate::api::Params) -> bool {
    match params.value("integration_data") {
        None | Some(Param::Null) | Some(Param::Hash(_)) => true,
        _ => false,
    }
}

/// Rails `render json: "Invalid integration data", status: :bad_request` emits the
/// unquoted string verbatim with an `application/json` content-type.
pub(super) fn invalid_integration_data_response() -> Response {
    let mut res = Response::new(axum::body::Body::from("Invalid integration data"));
    *res.status_mut() = StatusCode::BAD_REQUEST;
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res
}

/// Convert `params[:rules]` hash into the DB newline format, with
/// `validate_assignment_group_rules`' messages for out-of-range drops.
pub(super) fn parse_and_validate_rules(
    param: Option<&Param>,
    active_assignment_count: i64,
) -> Result<(Option<String>, Vec<&'static str>), Fallback> {
    let Some(p) = param else {
        return Ok((None, vec![]));
    };
    let Param::Hash(map) = p else {
        return Ok((p.text().filter(|s| !s.is_empty()).map(str::to_string), vec![]));
    };
    let mut out = String::new();
    let mut drops = vec![];
    if let Some(dl) = map.get("drop_lowest") {
        let v = dl
            .text()
            .map(|s| crate::api::paginate::ruby_to_i128(s) as i64)
            .unwrap_or(0);
        drops.push(v);
        out.push_str(&format!("drop_lowest:{v}\n"));
    }
    if let Some(dh) = map.get("drop_highest") {
        let v = dh
            .text()
            .map(|s| crate::api::paginate::ruby_to_i128(s) as i64)
            .unwrap_or(0);
        drops.push(v);
        out.push_str(&format!("drop_highest:{v}\n"));
    }
    if let Some(nd) = map.get("never_drop") {
        match nd {
            Param::List(items) => {
                for item in items {
                    let s = match item.text() {
                        Some(t) => t.to_string(),
                        None => match item {
                            Param::Null => String::new(),
                            Param::Bool(b) => if *b { "true" } else { "false" }.to_string(),
                            other => serde_json::to_string(&super::param_to_json(other)?).unwrap_or_default(),
                        },
                    };
                    out.push_str(&format!("never_drop:{s}\n"));
                }
            }
            Param::Null => {}
            other => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'each' for {}", crate::api::raised::receiver(other)),
                ));
            }
        }
    }
    let mut errors = vec![];
    if drops.iter().any(|v| *v < 0) {
        errors.push("Drop rules must be a positive number");
    }
    if drops.iter().any(|v| *v > active_assignment_count) {
        errors.push("Drop rules cannot be higher than the number of assignments");
    }
    Ok((Some(out), errors))
}

/// `render json: @assignment_group.errors` for the name length and rules
/// validations, in declaration order; None when the group is valid.
pub(super) fn group_errors(name: Option<&str>, rule_errors: &[&str]) -> Option<Value> {
    let mut errors = serde_json::Map::new();
    if name.is_some_and(|n| n.chars().count() > 255) {
        errors.insert(
            "name".into(),
            json!([{ "attribute": "name", "type": "too_long", "message": "is too long (maximum is 255 characters)" }]),
        );
    }
    if !rule_errors.is_empty() {
        let list: Vec<Value> =
            rule_errors.iter().map(|m| json!({ "attribute": "rules", "type": m, "message": m })).collect();
        errors.insert("rules".into(), Value::Array(list));
    }
    (!errors.is_empty()).then(|| json!({ "errors": errors }))
}

fn render_group_row(call: &Call, g: &adb::AssignmentGroup) -> Result<Response, Fallback> {
    let mut m = serde_json::Map::new();
    m.insert("id".into(), g.id.into());
    m.insert("name".into(), g.name.clone().map_or(Value::Null, Value::String));
    m.insert("position".into(), g.position.map_or(Value::Null, Value::from));
    m.insert("group_weight".into(), g.group_weight.map_or(Value::Null, Value::from));
    m.insert(
        "sis_source_id".into(),
        g.sis_source_id.clone().map_or(Value::Null, Value::String),
    );
    let idata = super::yaml_hash_to_json(g.integration_data.as_deref())?;
    m.insert("integration_data".into(), idata);
    // `validate_assignment_group_rules` calls `rules_hash(stringify_json_ids: true)`
    // during save, memoizing `@rules_hash` with stringified `never_drop` elements.
    m.insert(
        "rules".into(),
        Value::Object(canvas_serializers::assignment_group::rules_hash(
            g.rules.as_deref(),
            true,
        )),
    );
    Ok(call.json(Value::Object(m)))
}

async fn create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "manage_assignments_add"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if !check_integration_data(&call.params) {
        return Ok(invalid_integration_data_response());
    }

    let has_students = store::course_has_student_enrollments(pool, course.id).await?;

    let (rules, rule_errors) = parse_and_validate_rules(call.params.value("rules"), 0)?;
    if let Some(errors) = group_errors(call.params.get("name"), &rule_errors) {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, errors));
    }

    let raw_name = call.params.get("name").unwrap_or("").trim();
    let name = if raw_name.is_empty() { "Assignments" } else { raw_name };
    let default_name = singularize_en(name);
    let group_weight = match call.params.value("group_weight") {
        None | Some(Param::Null) => 0.0,
        Some(p) => {
            let v = param_to_f64(p).unwrap_or(0.0);
            if v.is_nan() { 0.0 } else { v }
        }
    };
    let position = match call.params.value("position") {
        Some(p) => match param_to_i32(p) {
            Some(pos) => pos,
            None => store::next_assignment_group_position(pool, course.id).await?,
        },
        None => store::next_assignment_group_position(pool, course.id).await?,
    };
    let sis_source_id = call.params.get("sis_source_id");
    let integration_data = match call.params.value("integration_data") {
        Some(Param::Hash(h)) if !h.is_empty() => Some(yaml_encode_param_hash(h)?),
        _ => None,
    };

    let created = store::create_assignment_group(
        pool,
        &store::NewAssignmentGroup {
            course_id: course.id,
            root_account_id: Some(course.root_account_id),
            name,
            default_assignment_name: &default_name,
            position,
            group_weight,
            rules: rules.as_deref(),
            sis_source_id,
            integration_data: integration_data.as_deref(),
            now,
        },
    )
    .await?;

    if has_students {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now).await?;
    }

    render_group_row(&call, &created)
}

async fn update_action(call: Call, raw_course: String, raw_group: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let group_id = parse_id(strip_json(&raw_group), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_group(pool, course.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "manage_assignments_edit"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if !check_integration_data(&call.params) {
        return Ok(invalid_integration_data_response());
    }

    let active_count = store::group_active_assignment_count(pool, course.id, group_id).await?;
    let (new_rules, rule_errors) = if call.params.has("rules") {
        parse_and_validate_rules(call.params.value("rules"), active_count)?
    } else {
        (existing.rules.clone(), vec![])
    };
    let rules_changed = new_rules != existing.rules;

    let new_weight = if call.params.has("group_weight") {
        match call.params.value("group_weight") {
            None | Some(Param::Null) => 0.0,
            Some(p) => {
                let v = param_to_f64(p).unwrap_or(0.0);
                if v.is_nan() { 0.0 } else { v }
            }
        }
    } else {
        existing.group_weight.unwrap_or(0.0)
    };
    let weight_changed = existing.group_weight != Some(new_weight);

    // `can_update_assignment_group?`: account members may; others not when a
    // published assignment of the group is in a closed grading period
    if weight_changed || rules_changed {
        let cmeta = store::course_write_meta(pool, course.id).await?;
        if super::grading_periods::group_locked_for(pool, (course.id, course.account_id, cmeta.enrollment_term_id), group_id, me, now).await? {
            return Ok(unauthorized(&call));
        }
    }
    let needs_recompute =
        (weight_changed || rules_changed) && store::course_has_student_enrollments(pool, course.id).await?;

    if let Some(errors) = group_errors(call.params.get("name"), &rule_errors) {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, errors));
    }
    let name_owned: String = if call.params.has("name") {
        let raw = call.params.get("name").unwrap_or("").trim();
        if raw.is_empty() {
            "Assignments".into()
        } else {
            raw.into()
        }
    } else {
        let cur = existing.name.as_deref().unwrap_or("").trim();
        if cur.is_empty() { "Assignments".into() } else { cur.into() }
    };
    let default_name = singularize_en(&name_owned);

    let position = if call.params.has("position") {
        match call.params.value("position").and_then(param_to_i32) {
            Some(pos) => Some(pos),
            None => existing.position,
        }
    } else {
        existing.position
    };

    let sis_source_id: Option<String> = if call.params.has("sis_source_id") {
        call.params.get("sis_source_id").map(str::to_string)
    } else {
        existing.sis_source_id.clone()
    };

    let integration_data: Option<String> = match call.params.value("integration_data") {
        Some(Param::Hash(incoming)) if !incoming.is_empty() => {
            // Merge into existing integration_data hash.
            let mut merged = match super::yaml_hash_to_json(
                existing.integration_data.as_deref(),
            )? {
                Value::Object(m) => m,
                _ => serde_json::Map::new(),
            };
            for (k, v) in incoming {
                merged.insert(k.clone(), super::param_to_json(v)?);
            }
            Some(super::yaml_encode_json_map(&merged)?)
        }
        _ => existing.integration_data.clone(),
    };

    let ag_mid = canvas_db::master_courses::content_migration_id(pool, "AssignmentGroup", group_id).await?;
    let mut mc_changed: Vec<&'static str> = Vec::new();
    if weight_changed {
        mc_changed.push("group_weight");
    }
    if rules_changed {
        mc_changed.push("rules");
    }
    if let Some(msg) = crate::master_courses::check_child_write_restrictions(
        pool,
        ag_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssignmentGroup,
        &mc_changed,
    )
    .await?
    {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            crate::master_courses::locked_error_reporter_json(&msg),
        ));
    }

    let updated = store::update_assignment_group(
        pool,
        &store::UpdateAssignmentGroup {
            id: group_id,
            course_id: course.id,
            name: &name_owned,
            default_assignment_name: &default_name,
            position,
            group_weight: new_weight,
            rules: new_rules.as_deref(),
            sis_source_id: sis_source_id.as_deref(),
            integration_data: integration_data.as_deref(),
            now,
        },
    )
    .await?;

    crate::master_courses::mark_downstream_if_child(
        pool,
        "AssignmentGroup",
        group_id,
        ag_mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::AssignmentGroup,
        &mc_changed,
        false,
        now,
    )
    .await?;

    if needs_recompute {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now).await?;
    }

    render_group_row(&call, &updated)
}

/// Cascade-destroy an active assignment (rubrics, conditional release, content tags,
/// sub-assignments, linked submittables, extra cascades, line items, soft-delete,
/// and Master Course downstream tag).
pub(super) async fn cascade_destroy_assignment(
    pool: &canvas_db::PgPool,
    aid: i64,
    group_id: Option<i64>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let mid = canvas_db::master_courses::content_migration_id(pool, "Assignment", aid).await?;
    store::destroy_assignment_rubric_associations(pool, aid, now).await?;
    store::destroy_assignment_conditional_release(pool, aid, now).await?;
    store::destroy_assignment_content_tags(pool, aid, now).await?;
    store::destroy_assignment_sub_assignments(pool, aid, now).await?;
    store::destroy_assignment_linked_submittables(pool, aid, now).await?;
    store::destroy_assignment_extra_cascades(pool, aid, now).await?;
    store::soft_delete_assignment_line_items(pool, aid, now).await?;
    store::soft_delete_assignment(pool, aid, group_id, now).await?;
    crate::master_courses::mark_downstream_if_child(
        pool,
        "Assignment",
        aid,
        mid.as_deref(),
        canvas_db::master_courses::RestrictedModel::Assignment,
        &[],
        true,
        now,
    )
    .await?;
    Ok(())
}

async fn destroy_action(call: Call, raw_course: String, raw_group: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let group_id = parse_id(strip_json(&raw_group), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_group(pool, course.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_delete, is_account_admin, can_manage_frozen) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let del = p.grants(c, me.map(UserId), "manage_assignments_delete");
            let acct_admin = p.grants(&p.facts.accounts[&AccountId(course.account_id)], me.map(UserId), "manage_grades");
            let frozen = p.grants(c, me.map(UserId), "manage_frozen_assignments");
            (del, acct_admin, frozen)
        })
        .await?;
    if !can_delete {
        return Ok(unauthorized(&call));
    }

    let cmeta = store::course_write_meta(pool, course.id).await?;
    let active_count = store::group_active_assignment_count(pool, course.id, group_id).await?;
    // the `:delete` grant's `account_membership_allows || !any_assignment_in_closed_grading_period?`
    if !is_account_admin
        && super::grading_periods::group_locked_for(pool, (course.id, course.account_id, cmeta.enrollment_term_id), group_id, me, now).await?
    {
        return Ok(unauthorized(&call));
    }

    let mut needs_recompute = false;
    let move_to: Option<i64> = if active_count > 0 {
        if let Some(raw_settings) = store::assignment_freezer_settings(pool).await? {
            if freezer_attr_enabled(&raw_settings, "assignment_group_id")
                && (me.is_none() || !can_manage_frozen)
                && store::group_has_frozen_assignment(pool, course.id, group_id).await?
            {
                let msg = "You cannot delete a group with a locked assignment.";
                return Ok(call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "workflow_state": [{ "attribute": "workflow_state", "type": msg, "message": msg }] } }),
                ));
            }
        }
        if let Some(raw_target) = call.params.get("move_assignments_to").filter(|s| !s.is_empty()) {
            let tid = parse_id(raw_target, "move_assignments_to")?;
            if store::find_active_assignment_group(pool, course.id, tid).await?.is_none() {
                return Ok(call.error(ApiError::NotFound));
            }
            needs_recompute = store::course_has_student_enrollments(pool, course.id).await?;
            Some(tid)
        } else {
            let ids = store::group_active_assignment_ids(pool, course.id, group_id).await?;
            for &aid in &ids {
                cascade_destroy_assignment(pool, aid, Some(group_id), now).await?;
            }
            store::mark_course_progressions_outdated(pool, course.id).await?;
            needs_recompute = store::course_has_student_enrollments(pool, course.id).await?;
            None
        }
    } else {
        None
    };

    // `move_assignments_to`, the controller's `recompute_student_scores`, then
    // `destroy`: the emptied group's scores are recomputed before they're deleted
    if let Some(target) = move_to {
        store::move_group_assignments(pool, course.id, group_id, target, now).await?;
    }
    if needs_recompute {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::Controller, now).await?;
    }
    store::destroy_assignment_group(pool, course.id, group_id, now).await?;
    render_group_row(&call, &existing)
}

async fn reorder_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "manage_assignments_edit"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let raw_order = match call.params.value("order") {
        None | Some(Param::Null) => return Err(Fallback::nil_method("split")),
        Some(Param::Str(s)) => s.as_str(),
        Some(Param::List(_)) => {
            // ActiveSupport `Array#split(",")` returns nested arrays; `update_order` / `map(&:to_i)` then calls `.to_i` on each element
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'to_i' for an instance of Array".to_string(),
            ));
        }
        Some(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'split' for {}", crate::api::raised::receiver(other)),
            ));
        }
    };
    let mut ids = Vec::new();
    for part in raw_order.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        ids.push(parse_id(p, "order id")?);
    }
    let new_order = store::reorder_assignment_groups(pool, course.id, &ids, now).await?;
    Ok(call.json(json!({ "reorder": true, "order": new_order })))
}

async fn reorder_assignments_action(
    call: Call,
    raw_course: String,
    raw_group: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let group_id = parse_id(strip_json(&raw_group), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let Some(_group) = store::find_active_assignment_group(pool, course.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "manage_assignments_edit"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let raw_order = match call.params.value("order") {
        None | Some(Param::Null) => return Err(Fallback::nil_method("split")),
        Some(Param::Str(s)) => s.as_str(),
        Some(Param::List(_)) => {
            // ActiveSupport `Array#split(",")` returns nested arrays; `update_order` / `map(&:to_i)` then calls `.to_i` on each element
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'to_i' for an instance of Array".to_string(),
            ));
        }
        Some(other) => {
            return Err(Fallback::raised(
                "NoMethodError",
                format!("undefined method 'split' for {}", crate::api::raised::receiver(other)),
            ));
        }
    };

    let mut ids = Vec::new();
    for part in raw_order.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        ids.push(p.parse::<i64>().unwrap_or(0));
    }

    let cmeta = store::course_write_meta(pool, course.id).await?;
    let prev_groups = store::active_assignment_groups_for_ids(pool, course.id, &ids).await?;
    let moved_ids: Vec<i64> = prev_groups
        .iter()
        .filter(|(_, gid)| *gid != Some(group_id))
        .map(|(aid, _)| *aid)
        .collect();
    let moving_across_groups = !moved_ids.is_empty();

    if moving_across_groups
        && super::grading_periods::moves_locked_for(pool, (course.id, course.account_id, cmeta.enrollment_term_id), moved_ids.clone(), me, now)
            .await?
    {
        return Ok(call.enc.render(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "Cannot move assignments due to closed grading periods" }),
        ));
    }
    let has_students = store::course_has_student_enrollments(pool, course.id).await?;

    let new_order = store::reorder_group_assignments(pool, course.id, group_id, &ids, now).await?;
    for aid in moved_ids {
        canvas_db::master_courses::mark_downstream_changes(
            pool,
            "Assignment",
            aid,
            canvas_db::master_courses::RestrictedModel::Assignment,
            &["assignment_group_id"],
            false,
            now,
        )
        .await?;
        if let Some(("Quizzes::Quiz", qid)) =
            canvas_db::master_courses::find_assignment_submittable(pool, aid, Some("online_quiz"))
                .await?
        {
            canvas_db::master_courses::mark_downstream_changes(
                pool,
                "Quizzes::Quiz",
                qid,
                canvas_db::master_courses::RestrictedModel::Quiz,
                &["assignment_group_id"],
                false,
                now,
            )
            .await?;
        }
    }
    if has_students {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::Controller, now).await?;
    }
    Ok(call.json(json!({ "reorder": true, "order": new_order })))
}
