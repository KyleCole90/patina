//! `SisApiController#sis_assignments`:
//! - `GET /api/sis/accounts/:account_id/assignments`
//! - `GET /api/sis/courses/:course_id/assignments`

use std::collections::{BTreeSet, HashMap};

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use canvas_core::yaml;
use canvas_db::feature_flags::ContextRef;
use canvas_db::sis_jobs_rows::{
    self as db, SisAccountRow, SisAssignmentGroupRow, SisAssignmentRow, SisCourseRow, SisOverrideRow,
    SisSectionRow,
};
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, find_sis_account, iso8601_opt, parse_canvas_time, require_user, ruby_array, strip_json,
    unauthorized, yaml_to_json,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::ported;

const SET_TYPE_NOOP: &str = "Noop";
const NOOP_MASTERY_PATHS: i64 = 1;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/sis/accounts/{account_id}/assignments", ported(get(account_assignments)))
        .route("/api/sis/accounts/{account_id}/assignments.json", ported(get(account_assignments)))
        .route("/api/sis/courses/{course_id}/assignments", ported(get(course_assignments)))
        .route("/api/sis/courses/{course_id}/assignments.json", ported(get(course_assignments)))
        .route(
            "/api/sis/courses/{course_id}/disable_post_to_sis",
            ported(put(disable_post_to_sis)),
        )
        .route(
            "/api/sis/courses/{course_id}/disable_post_to_sis.json",
            ported(put(disable_post_to_sis)),
        )
}

async fn disable_post_to_sis(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let json_req = req.uri().path().ends_with(".json");
    api::serve_json(app, req, move |call| disable_post_to_sis_action(call, course_id, json_req)).await
}

async fn disable_post_to_sis_action(call: Call, raw_course_id: String, json_req: bool) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_sis_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_edit = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "manage_assignments_edit"))
        .await?;
    if !can_edit {
        let ct = if json_req { "application/json" } else { "text/html" };
        return Ok((StatusCode::UNAUTHORIZED, [(axum::http::header::CONTENT_TYPE, ct)]).into_response());
    }
    let pool = call.ctx.app.db.default_pool();
    let dates = if let Some(raw_gp) = call.params.get("grading_period_id").filter(|s| !s.trim().is_empty()) {
        let gp = match crate::api::find::where_id(raw_gp) {
            Some(gp_id) => db::find_grading_period_for_course(pool, course.id, gp_id).await?,
            None => None,
        };
        let Some(gp) = gp else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "code": "not_found",
                    "error": "The Grading Period cannot be found"
                }),
            )));
        };
        Some((gp.start_date, gp.end_date))
    } else {
        None
    };
    db::disable_post_to_sis_assignments(pool, course.id, dates).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn account_assignments(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| sis_assignments_action(call, ContextKind::Account(account_id))).await
}

async fn course_assignments(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| sis_assignments_action(call, ContextKind::Course(course_id))).await
}

enum ContextKind {
    Account(String),
    Course(String),
}

enum LoadedContext {
    Account(SisAccountRow),
    Course(SisCourseRow),
}

async fn find_sis_course(call: &Call, raw: &str) -> Result<Result<SisCourseRow, Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let clean = strip_json(raw).trim();
    let row = match clean {
        s if s.starts_with("sis_course_id:") => {
            let val = &s["sis_course_id:".len()..];
            db::find_sis_course_by_sis_id(pool, "sis_source_id", val, Some(call.ctx.domain_root_account.id)).await?
        }
        s if s.starts_with("sis_integration_id:") => {
            let val = &s["sis_integration_id:".len()..];
            db::find_sis_course_by_sis_id(pool, "integration_id", val, Some(call.ctx.domain_root_account.id)).await?
        }
        s if s.starts_with("lti_context_id:") => {
            let val = &s["lti_context_id:".len()..];
            db::find_sis_course_by_sis_id(pool, "lti_context_id", val, None).await?
        }
        s if s.starts_with("uuid:") => {
            let val = &s["uuid:".len()..];
            db::find_sis_course_by_sis_id(pool, "uuid", val, None).await?
        }
        s => match crate::api::find::course_id(call, s).await? {
            Some(id) => db::find_sis_course(pool, id).await?,
            None => None,
        },
    };
    match row {
        Some(c) => Ok(Ok(c)),
        None => Ok(Err(call.error(ApiError::NotFound))),
    }
}

async fn sis_grade_export_enabled(call: &Call, ctx: &LoadedContext) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let flag_ref = match ctx {
        LoadedContext::Account(a) => ContextRef::Account(a.id),
        LoadedContext::Course(c) => ContextRef::Course(c.id),
    };
    if let Some(target) = Target::load(&env, flag_ref).await? {
        if env.feature_enabled(&target, "post_grades").await? {
            return Ok(true);
        }
    }
    let (course_id, account_id) = match ctx {
        LoadedContext::Account(a) => (None, a.id),
        LoadedContext::Course(c) => (Some(c.id), c.account_id),
    };
    let account_chain = db::account_chain_ids(pool, account_id).await?;
    if db::has_post_grades_lti1_tool(pool, course_id, &account_chain).await? {
        return Ok(true);
    }
    if !db::any_lti2_message_handlers(pool).await? {
        return Ok(false);
    }
    let root = *account_chain.last().unwrap_or(&account_id);
    let target = Target::account(&env, root).await?;
    let migrated = env.feature_enabled(&target, "lti_asset_processor_tii_migration").await?;
    let (kind, id) = course_id.map_or(("Account", account_id), |id| ("Course", id));
    Ok(!canvas_db::nav_tabs::lti2_launch_apps(
        pool, kind, id, &account_chain, "post_grades", migrated,
    ).await?.is_empty())
}

fn decode_integration_data(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(text) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Value::Object(Map::new()));
    };
    match crate::api::raised::yaml(text)? {
        yaml::Value::Nil => Ok(Value::Object(Map::new())),
        v => yaml_to_json(&v),
    }
}

fn course_attrs_json(c: &SisCourseRow) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(c.id));
    m.insert("name".into(), json!(c.name));
    m.insert("integration_id".into(), json!(c.integration_id));
    m.insert("sis_id".into(), json!(c.sis_source_id));
    Value::Object(m)
}

fn assignment_group_json(g: &SisAssignmentGroupRow) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(g.id));
    m.insert("name".into(), json!(g.name));
    m.insert("sis_source_id".into(), json!(g.sis_source_id));
    m.insert("integration_data".into(), decode_integration_data(g.integration_data.as_deref())?);
    m.insert("group_weight".into(), json!(g.group_weight));
    Ok(Value::Object(m))
}

fn section_json(
    sec: &SisSectionRow,
    assignment: &SisAssignmentRow,
    courses: &HashMap<i64, SisCourseRow>,
    overrides: &[&SisOverrideRow],
) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(sec.id));
    m.insert("name".into(), json!(sec.name));
    m.insert("integration_id".into(), json!(sec.integration_id));
    m.insert("sis_id".into(), json!(sec.sis_source_id));
    let origin = sec
        .nonxlist_course_id
        .and_then(|id| courses.get(&id))
        .unwrap_or_else(|| &courses[&sec.course_id]);
    m.insert("origin_course".into(), course_attrs_json(origin));
    if sec.nonxlist_course_id.is_some() {
        m.insert("xlist_course".into(), course_attrs_json(&courses[&sec.course_id]));
    }
    if let Some(ov) = overrides
        .iter()
        .find(|o| o.set_type.as_deref() == Some("CourseSection") && o.set_id == Some(sec.id))
    {
        let mut om = Map::new();
        om.insert("id".into(), json!(ov.id));
        om.insert("due_at".into(), iso8601_opt(ov.due_at));
        om.insert("unlock_at".into(), iso8601_opt(ov.unlock_at));
        om.insert("lock_at".into(), iso8601_opt(ov.lock_at));
        om.insert("override_title".into(), json!(ov.title));
        m.insert("override".into(), Value::Object(om));
    }
    let _ = assignment;
    Value::Object(m)
}

async fn sis_assignments_action(call: Call, kind: ContextKind) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let include_student_overrides = includes.iter().any(|s| s == "student_overrides");

    let ctx = match kind {
        ContextKind::Account(raw) => match find_sis_account(&call, &raw).await? {
            Ok(a) => LoadedContext::Account(a),
            Err(res) => return Ok(res),
        },
        ContextKind::Course(raw) => match find_sis_course(&call, &raw).await? {
            Ok(c) => LoadedContext::Course(c),
            Err(res) => return Ok(res),
        },
    };

    // 1. require_view_all_grades
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = match &ctx {
        LoadedContext::Account(a) => GroupScope {
            users: me.map(UserId).into_iter().collect(),
            accounts: vec![AccountId(a.id)],
            ..Default::default()
        },
        LoadedContext::Course(c) => GroupScope {
            users: me.map(UserId).into_iter().collect(),
            courses: vec![CourseId(c.id)],
            ..Default::default()
        },
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_view = perm
        .ask(|p| match &ctx {
            LoadedContext::Account(a) => p.grants(p.account(AccountId(a.id)), me.map(UserId), "view_all_grades"),
            LoadedContext::Course(c) => p.grants(&p.facts.courses[&CourseId(c.id)], me.map(UserId), "view_all_grades"),
        })
        .await?;
    if !can_view {
        return Ok(unauthorized(&call));
    }

    // 2. require_grade_export
    if !sis_grade_export_enabled(&call, &ctx).await? {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({
                "code": "not_enabled",
                "error": "A SIS integration is not configured and the bulk SIS Grade Export feature is not enabled"
            }),
        )));
    }

    // 3. require_published_course
    if let LoadedContext::Course(c) = &ctx {
        if !matches!(c.workflow_state.as_str(), "available" | "completed") {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({
                    "code": "unpublished_course",
                    "error": "Grade data is not available for non-published courses"
                }),
            )));
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let course_ids = match &ctx {
        LoadedContext::Account(a) => {
            let mut acc_ids = vec![a.id];
            acc_ids.extend(db::sub_account_ids_recursive(pool, a.id).await?);
            let starts_before = call.params.get("starts_before").and_then(parse_canvas_time);
            let ends_after = call.params.get("ends_after").and_then(parse_canvas_time);
            db::published_course_ids_for_accounts(pool, &acc_ids, starts_before, ends_after).await?
        }
        LoadedContext::Course(c) => vec![c.id],
    };

    let total = db::count_sis_assignments(pool, &course_ids).await?;
    let Some(page) = Page::from_params(&call.params, total as usize) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let assignments = match i64::try_from((page.current - 1) * i128::from(page.per_page)) {
        Ok(offset) => db::list_sis_assignments(pool, &course_ids, page.per_page, offset).await?,
        Err(_) => vec![],
    };

    // Batch-preload associations
    let group_ids: Vec<i64> = assignments
        .iter()
        .filter_map(|a| a.assignment_group_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let groups: HashMap<i64, SisAssignmentGroupRow> = db::assignment_groups_by_ids(pool, &group_ids)
        .await?
        .into_iter()
        .map(|g| (g.id, g))
        .collect();

    let a_course_ids: Vec<i64> = assignments
        .iter()
        .map(|a| a.context_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let sections_vec = db::active_sections_for_courses(pool, &a_course_ids).await?;
    let all_course_ids: Vec<i64> = a_course_ids
        .iter()
        .copied()
        .chain(sections_vec.iter().filter_map(|s| s.nonxlist_course_id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let courses: HashMap<i64, SisCourseRow> = db::sis_courses_by_ids(pool, &all_course_ids)
        .await?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();

    let mut sections_by_course: HashMap<i64, Vec<&SisSectionRow>> = HashMap::new();
    for s in &sections_vec {
        sections_by_course.entry(s.course_id).or_default().push(s);
    }

    let a_ids: Vec<i64> = assignments.iter().map(|a| a.id).collect();
    let overrides_vec = db::active_overrides_for_assignments(pool, &a_ids).await?;
    let mut overrides_by_assignment: HashMap<i64, Vec<&SisOverrideRow>> = HashMap::new();
    for o in &overrides_vec {
        if let Some(aid) = o.assignment_id {
            overrides_by_assignment.entry(aid).or_default().push(o);
        }
    }

    let student_overrides = if include_student_overrides {
        students_by_override(pool, &overrides_vec, &assignments, &courses).await?
    } else {
        HashMap::new()
    };

    let mut out = Vec::with_capacity(assignments.len());
    for a in &assignments {
        let ovs = overrides_by_assignment.get(&a.id).map(Vec::as_slice).unwrap_or(&[]);
        let due_at = a.due_at.or_else(|| {
            ovs.iter()
                .find(|o| o.set_type.as_deref() == Some(SET_TYPE_NOOP) && o.set_id == Some(NOOP_MASTERY_PATHS))
                .and_then(|o| o.due_at)
        });
        let sub_types: Vec<Value> = a
            .submission_types
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_string()))
            .collect();
        let include_in_final_grade = !(a.omit_from_final_grade || a.grading_type.as_deref() == Some("not_graded"));

        let mut m = Map::new();
        m.insert("id".into(), json!(a.id));
        m.insert("created_at".into(), iso8601_opt(a.created_at));
        m.insert("due_at".into(), iso8601_opt(due_at));
        m.insert("unlock_at".into(), iso8601_opt(a.unlock_at));
        m.insert("lock_at".into(), iso8601_opt(a.lock_at));
        m.insert("points_possible".into(), json!(a.points_possible));
        m.insert("integration_id".into(), json!(a.integration_id));
        m.insert("integration_data".into(), decode_integration_data(a.integration_data.as_deref())?);
        m.insert("name".into(), json!(a.title));
        if a.context_type == "Course" {
            m.insert("course_id".into(), json!(a.context_id));
        }
        m.insert("submission_types".into(), Value::Array(sub_types));
        m.insert("include_in_final_grade".into(), Value::Bool(include_in_final_grade));
        if let Some(gid) = a.assignment_group_id {
            if let Some(g) = groups.get(&gid) {
                m.insert("assignment_group".into(), assignment_group_json(g)?);
            }
        }
        let mut secs = sections_by_course.get(&a.context_id).cloned().unwrap_or_default();
        if a.only_visible_to_overrides {
            let allowed_sec_ids: BTreeSet<i64> = ovs
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
                .filter_map(|o| o.set_id)
                .collect();
            secs.retain(|s| allowed_sec_ids.contains(&s.id));
        }
        let secs_json: Vec<Value> = secs
            .into_iter()
            .map(|s| section_json(s, a, &courses, ovs))
            .collect();
        if include_student_overrides {
            let user_overrides = ovs.iter().filter_map(|ov| {
                let students = student_overrides.get(&ov.id)?;
                Some(json!({
                    "id": ov.id, "title": ov.title, "due_at": iso8601_opt(ov.due_at),
                    "unlock_at": iso8601_opt(ov.unlock_at), "lock_at": iso8601_opt(ov.lock_at),
                    "students": students,
                }))
            }).collect();
            m.insert("user_overrides".into(), Value::Array(user_overrides));
        }
        m.insert("sections".into(), Value::Array(secs_json));
        out.push(Value::Object(m));
    }

    let base = match &ctx {
        LoadedContext::Account(a) => format!("{}/api/sis/accounts/{}/assignments", call.origin, a.id),
        LoadedContext::Course(c) => format!("{}/api/sis/courses/{}/assignments", call.origin, c.id),
    };
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn students_by_override(
    pool: &canvas_db::PgPool,
    overrides: &[SisOverrideRow],
    assignments: &[SisAssignmentRow],
    courses: &HashMap<i64, SisCourseRow>,
) -> Result<HashMap<i64, Vec<Value>>, Fallback> {
    use canvas_db::serializer_rows::{self, Pseudonym};
    let ids: Vec<_> = overrides.iter().map(|o| o.id).collect();
    let students = db::active_override_students(pool, &ids).await?;
    let users: Vec<_> = students.iter().map(|s| s.user_id).collect();
    let mut logins: HashMap<i64, Vec<Pseudonym>> = HashMap::new();
    for p in serializer_rows::pseudonyms(pool, &users).await? {
        logins.entry(p.user_id).or_default().push(p);
    }
    let contexts: HashMap<_, _> = assignments.iter().map(|a| (a.id, a.context_id)).collect();
    let by_override: HashMap<_, _> = overrides.iter().filter_map(|o| {
        Some((o.id, *contexts.get(&o.assignment_id?)?))
    }).collect();
    let mut enrolled = HashMap::new();
    for course in by_override.values().copied().collect::<BTreeSet<_>>() {
        for (user, login) in serializer_rows::enrollment_sis_pseudonyms(pool, course, &users).await? {
            enrolled.insert((course, user), login);
        }
    }
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    for student in students {
        let id = student.assignment_override_id;
        let user = student.user_id;
        let Some(course) = by_override.get(&id).and_then(|cid| courses.get(cid)) else { continue };
        let sis = canvas_serializers::sis::exact_sis(
            logins.get(&user).map(Vec::as_slice).unwrap_or_default(),
            enrolled.get(&(course.id, user)).copied(),
            course.root_account_id,
        );
        out.entry(id).or_default().push(json!({
            "user_id": user, "sis_user_id": sis.and_then(|p| p.sis_user_id.as_deref()),
        }));
    }
    Ok(out)
}
