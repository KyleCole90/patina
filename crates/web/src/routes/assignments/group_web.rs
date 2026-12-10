//! Web `AssignmentGroupsController` actions on `/courses/{course_id}/assignment_groups/{id}`:
//! - `GET    /courses/{course_id}/assignment_groups/{id}` (`show`)
//! - `PUT    /courses/{course_id}/assignment_groups/{id}` (`update`)
//! - `PATCH  /courses/{course_id}/assignment_groups/{id}` (`update`)
//! - `DELETE /courses/{course_id}/assignment_groups/{id}` (`destroy`)
//! - `POST   /courses/{course_id}/assignment_groups/{id}` (`_method=put|patch|delete`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use super::super::courses::{Outcome, accept_language, english, english_context, find_course, unauthorized};
use super::super::grading_content::serve_web;
use super::{CwPerm, param_to_f64, parse_id, singularize_en};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

fn strip_json(s: &str) -> &str {
    s.strip_suffix(".json").unwrap_or(s)
}

fn wants_json(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return true;
    }
    let Some(accept) = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let mut best_json = None::<f32>;
    let mut best_html = None::<f32>;
    for part in accept.split(',') {
        let mut pieces = part.trim().split(';');
        let media = pieces.next().unwrap_or("").trim().to_ascii_lowercase();
        let mut q = 1.0_f32;
        for p in pieces {
            if let Some(v) = p.trim().strip_prefix("q=") {
                q = v.trim().parse().unwrap_or(1.0);
            }
        }
        if media == "application/json" || media == "text/json" {
            best_json = Some(best_json.map_or(q, |cur| cur.max(q)));
        } else if media == "text/html" || media == "application/xhtml+xml" || media == "*/*" {
            best_html = Some(best_html.map_or(q, |cur| cur.max(q)));
        }
    }
    match (best_json, best_html) {
        (Some(j), Some(h)) => j > h,
        (Some(j), None) => j > 0.0,
        _ => false,
    }
}

fn ar_row_as_json(raw: &str) -> Result<serde_json::Map<String, Value>, Fallback> {
    let Ok(Value::Object(mut row)) = serde_json::from_str::<Value>(raw) else {
        return Err(Fallback::AFTER_WRITE);
    };
    for (k, v) in row.iter_mut() {
        if let (true, Value::String(t)) = (k.ends_with("_at"), &*v) {
            let t = chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f")
                .map_err(|_| Fallback::AFTER_WRITE)?;
            *v = json!(api::json::time(t.and_utc()));
        }
    }
    Ok(row)
}

fn with_flash_notice(call: &Call, headers: &HeaderMap, mut res: Response, msg: &str) -> Response {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    {
        let key = &call.ctx.app.cookie_key;
        let now = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, headers, now);
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                (
                    "flashes",
                    marshal_hash(vec![(
                        "notice",
                        SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8),
                    )]),
                ),
            ]),
        );
        res.headers_mut().append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    }
    res
}

fn ordered_group_json(row: &serde_json::Map<String, Value>, extra: &[(&str, Value)]) -> String {
    const ORDER: &[&str] = &[
        "id",
        "name",
        "rules",
        "default_assignment_name",
        "position",
        "assignment_weighting_scheme",
        "group_weight",
        "context_id",
        "context_type",
        "workflow_state",
        "created_at",
        "updated_at",
        "cloned_item_id",
        "context_code",
        "migration_id",
        "sis_source_id",
        "integration_data",
        "root_account_id",
    ];
    let mut out = String::from("{");
    let mut first = true;
    let mut push = |k: &str, v: &Value| {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&serde_json::to_string(k).unwrap_or_default());
        out.push(':');
        out.push_str(&serde_json::to_string(v).unwrap_or_else(|_| "null".into()));
    };
    for &k in ORDER {
        if let Some(v) = row.get(k) {
            push(k, v);
        }
    }
    for (k, v) in row {
        if !ORDER.contains(&k.as_str()) {
            push(k, v);
        }
    }
    for (k, v) in extra {
        push(k, v);
    }
    out.push('}');
    out
}

fn json_raw_ok(body: String) -> Response {
    let mut res = Response::new(axum::body::Body::from(body));
    *res.status_mut() = StatusCode::OK;
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res
}

async fn load_group_row_json(
    pool: &canvas_db::PgPool,
    group_id: i64,
) -> Result<serde_json::Map<String, Value>, Fallback> {
    let raw = store::assignment_group_row_json(pool, group_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let mut row = ar_row_as_json(&raw)?;
    if row.get("integration_data").is_none_or(Value::is_null) {
        row.insert("integration_data".into(), json!({}));
    }
    if let Some(Value::Number(w)) = row.get("group_weight") {
        row.insert("group_weight".into(), json!(w.as_f64().unwrap_or(0.0)));
    }
    Ok(row)
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn web_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let json = wants_json(&req);
    serve_web(app, req, false, move |call| {
        web_show_action(call, course_id, id, lang, headers, json)
    })
    .await
}

pub(super) async fn web_update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let json = wants_json(&req);
    serve_web(app, req, true, move |call| {
        web_update_action(call, course_id, id, lang, headers, json)
    })
    .await
}

pub(super) async fn web_destroy(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let json = wants_json(&req);
    serve_web(app, req, true, move |call| {
        web_destroy_action(call, course_id, id, lang, headers, json)
    })
    .await
}

pub(super) async fn web_post_override(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let json = wants_json(&req);
    serve_web(app, req, true, move |call| async move {
        match call.params.get("_method").map(str::to_ascii_lowercase).as_deref() {
            Some("put" | "patch") => web_update_action(call, course_id, id, lang, headers, json).await,
            Some("delete") => web_destroy_action(call, course_id, id, lang, headers, json).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

async fn web_show_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
    headers: HeaderMap,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let group_id = parse_id(strip_json(&raw_id), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let existing = store::find_active_assignment_group(pool, course.id, group_id).await?;
    let Some(_group) = existing else {
        // Check if soft-deleted in this course (redirect with notice) vs missing (404)
        let raw_any = store::assignment_group_row_json(pool, group_id).await?;
        if let Some(raw) = raw_any {
            if let Ok(row) = ar_row_as_json(&raw) {
                if row.get("context_id").and_then(Value::as_i64) == Some(course.id)
                    && row.get("workflow_state").and_then(Value::as_str) == Some("deleted")
                {
                    let loc = format!("{}/assignments.{}", call.origin, course.id);
                    return Ok(with_flash_notice(
                        &call,
                        &headers,
                        crate::redirect::found(&loc),
                        "This group has been deleted",
                    ));
                }
            }
        }
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_read, can_create, can_update, can_delete) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let u = me.map(UserId);
            let cr = p.grants(c, u, "manage_assignments_add");
            let up = p.grants(c, u, "manage_assignments_edit");
            let dl = p.grants(c, u, "manage_assignments_delete");
            let rd = ["read", "view_all_grades", "manage_grades"].iter().any(|r| p.grants(c, u, r)) || cr || up;
            (rd, cr, up, dl)
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    if !wants_json {
        let loc = format!("{}/courses/{}/assignments.{}", call.origin, course.id, course.id);
        return Ok(crate::redirect::found(&loc));
    }
    let row = load_group_row_json(pool, group_id).await?;
    let body = format!(
        "{{\"assignment_group\":{}}}",
        ordered_group_json(
            &row,
            &[(
                "permissions",
                json!({ "read": can_read, "create": can_create, "update": can_update, "delete": can_delete }),
            )],
        )
    );
    Ok(json_raw_ok(body))
}

async fn web_update_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
    headers: HeaderMap,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let Some(Param::Hash(gp)) = call.params.value("assignment_group") else {
        let at = crate::page::error_pages::ErrorAt::new("Course", course.id, None);
        return Err(Fallback::parameter_missing_at(at));
    };
    if let Some(id_val) = gp.get("integration_data") {
        let ok = matches!(id_val, Param::Hash(_)) || id_val.text().is_some_and(str::is_empty);
        if !ok {
            return Ok(super::groups_api::invalid_integration_data_response());
        }
    }

    let group_id = parse_id(strip_json(&raw_id), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = store::find_active_assignment_group(pool, course.id, group_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (can_read, can_create, can_update, can_delete) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let u = me.map(UserId);
            let cr = p.grants(c, u, "manage_assignments_add");
            let up = p.grants(c, u, "manage_assignments_edit");
            let dl = p.grants(c, u, "manage_assignments_delete");
            let rd = ["read", "view_all_grades", "manage_grades"].iter().any(|r| p.grants(c, u, r)) || cr || up;
            (rd, cr, up, dl)
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    if gp.contains_key("assignment_weighting_scheme") {
        return Err(Fallback("assignment_groups#update web complex params"));
    }

    let now = call.ctx.clock.now_naive();
    // `assignment_groups#update` has no `can_update_assignment_group?` check
    let active_count = if gp.contains_key("rules") {
        store::group_active_assignment_count(pool, course.id, group_id).await?
    } else {
        0
    };
    let (parsed_rules, rule_errors) = if gp.contains_key("rules") {
        super::groups_api::parse_and_validate_rules(gp.get("rules"), active_count)?
    } else {
        (None, vec![])
    };
    let raw_name_param = gp.get("name").and_then(Param::text);
    if let Some(errors) = super::groups_api::group_errors(raw_name_param, &rule_errors) {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, errors));
    }

    let name_owned: String = if let Some(v) = gp.get("name") {
        let raw = v.text().unwrap_or("").trim();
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

    let new_weight = if let Some(v) = gp.get("group_weight") {
        param_to_f64(v).filter(|w| !w.is_nan()).unwrap_or(0.0)
    } else {
        existing.group_weight.unwrap_or(0.0)
    };
    let new_position = match gp.get("position").and_then(super::param_to_i32) {
        Some(pos) => Some(pos),
        None => existing.position,
    };
    let new_rules = if gp.contains_key("rules") {
        parsed_rules
    } else {
        existing.rules.clone()
    };
    let new_sis = if gp.contains_key("sis_source_id") {
        gp.get("sis_source_id").and_then(Param::text).map(str::to_string)
    } else {
        existing.sis_source_id.clone()
    };
    let new_idata = if gp.contains_key("integration_data") {
        match gp.get("integration_data") {
            Some(Param::Hash(h)) if !h.is_empty() => Some(super::yaml_encode_param_hash(h)?),
            _ => None,
        }
    } else {
        existing.integration_data.clone()
    };
    let rules_changed = new_rules != existing.rules;
    let weight_changed = existing.group_weight.is_none_or(|w| (w - new_weight).abs() > f64::EPSILON);

    store::update_assignment_group(
        pool,
        &store::UpdateAssignmentGroup {
            id: group_id,
            course_id: course.id,
            name: &name_owned,
            default_assignment_name: &default_name,
            position: new_position,
            group_weight: new_weight,
            rules: new_rules.as_deref(),
            sis_source_id: new_sis.as_deref(),
            integration_data: new_idata.as_deref(),
            now,
        },
    )
    .await?;

    if (weight_changed || rules_changed) && store::course_has_student_enrollments(pool, course.id).await? {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now).await?;
    }

    let flash = "Assignment Group was successfully updated.";
    if !wants_json {
        let loc = format!("{}/courses/{}/assignments", call.origin, course.id);
        return Ok(with_flash_notice(&call, &headers, crate::redirect::found(&loc), flash));
    }
    let row = load_group_row_json(pool, group_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let body = format!(
        "{{\"assignment_group\":{}}}",
        ordered_group_json(
            &row,
            &[(
                "permissions",
                json!({ "read": can_read, "create": can_create, "update": can_update, "delete": can_delete }),
            )],
        )
    );
    let res = json_raw_ok(body);
    Ok(with_flash_notice(&call, &headers, res, flash))
}

async fn web_destroy_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
    _headers: HeaderMap,
    wants_json: bool,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let group_id = parse_id(strip_json(&raw_id), "assignment_group_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(_existing) = store::find_active_assignment_group(pool, course.id, group_id).await? else {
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
    let (can_delete, is_account_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let del = p.grants(c, me.map(UserId), "manage_assignments_delete");
            let acct_admin = p.grants(&p.facts.accounts[&AccountId(course.account_id)], me.map(UserId), "manage_grades");
            (del, acct_admin)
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
        let plugins = adb::active_plugin_names(pool, &["assignment_freezer"]).await?;
        if !plugins.is_empty() {
            return Err(Fallback("assignment_group destroy web assignment_freezer"));
        }
        if let Some(raw_target) = call.params.get("move_assignments_to").filter(|s| !s.is_empty()) {
            let tid = parse_id(raw_target, "move_assignments_to")?;
            if store::find_active_assignment_group(pool, course.id, tid).await?.is_none() {
                return Ok(call.error(ApiError::NotFound));
            }
            // unlike the API, `AssignmentGroupsController#destroy` doesn't recompute
            Some(tid)
        } else {
            let ids = store::group_active_assignment_ids(pool, course.id, group_id).await?;
            for &aid in &ids {
                if store::is_master_course_child_content(pool, "Assignment", aid).await?
                    || store::assignment_has_submittables_or_tags(pool, aid).await?
                    || store::assignment_grading_rubric_association_active(pool, aid).await?
                    || store::assignment_has_conditional_release_rows(pool, aid).await?
                {
                    return Err(Fallback("assignment_group destroy web cascading active assignments"));
                }
            }
            for &aid in &ids {
                store::soft_delete_assignment(pool, aid, Some(group_id), now).await?;
            }
            store::mark_course_progressions_outdated(pool, course.id).await?;
            needs_recompute = store::course_has_student_enrollments(pool, course.id).await?;
            None
        }
    } else {
        None
    };

    if let Some(target) = move_to {
        store::move_group_assignments(pool, course.id, group_id, target, now).await?;
    }
    store::destroy_assignment_group(pool, course.id, group_id, now).await?;
    if needs_recompute {
        super::recompute_student_scores(call.ctx.app.test_mode, pool, course.id, super::RecomputeFrom::AfterSave, now).await?;
    }

    if !wants_json {
        let loc = format!("{}/courses/{}/assignments", call.origin, course.id);
        return Ok(crate::redirect::found(&loc));
    }
    let row = load_group_row_json(pool, group_id).await?;
    let body = format!(
        "{{\"assignment_group\":{},\"new_assignment_group\":null}}",
        ordered_group_json(&row, &[("active_assignments", json!([]))]),
    );
    Ok(json_raw_ok(body))
}
