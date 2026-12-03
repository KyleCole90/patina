//! `LearningMasteryGradebookSettingsApiController` & `LmgbUserDetailsController`.
//! - `GET /api/v1/courses/{course_id}/learning_mastery_gradebook_settings`
//! - `PUT /api/v1/courses/{course_id}/learning_mastery_gradebook_settings`
//! - `GET /api/v1/courses/{course_id}/users/{id}/lmgb_user_details`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::outcomes_rubrics_rows as db;
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, Perm, ScopeKind, load_context, opt_time, parse_id, reject, resolve_course_students,
    scope_for_context, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

const VALID_SECONDARY_INFO: &[&str] = &["none", "sis_id", "integration_id", "login_id"];
const VALID_NAME_DISPLAY: &[&str] = &["first_last", "last_first"];
const VALID_STUDENTS_PER_PAGE: &[i64] = &[15, 30, 50, 100];
const VALID_SCORE_DISPLAY: &[&str] = &["icon_only", "icon_and_points", "icon_and_label"];
const VALID_OUTCOME_ARRANGEMENT: &[&str] = &["alphabetical", "custom", "upload_order"];

pub async fn settings_show(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show_settings(call, course_id)).await
}

pub async fn settings_update(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| update_settings(call, course_id)).await
}

pub async fn user_details(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| show_user_details(call, course_id, user_id)).await
}

fn yaml_to_json(v: &Yaml) -> Option<Value> {
    match v {
        Yaml::Nil => Some(Value::Null),
        Yaml::Bool(b) => Some(json!(b)),
        Yaml::Int(n) => Some(json!(n)),
        Yaml::Float(f) => serde_json::Number::from_f64(*f).map(Value::Number),
        Yaml::Str(s) | Yaml::Symbol(s) => Some(Value::String(s.clone())),
        Yaml::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(yaml_to_json(item)?);
            }
            Some(Value::Array(out))
        }
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let key = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    _ => return None,
                };
                m.insert(key, yaml_to_json(val)?);
            }
            Some(Value::Object(m))
        }
        _ => None,
    }
}

fn json_to_yaml(v: &Value) -> Yaml {
    match v {
        Value::Null => Yaml::Nil,
        Value::Bool(b) => Yaml::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Yaml::Int(i)
            } else {
                Yaml::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Yaml::Str(s.clone()),
        Value::Array(a) => Yaml::Array(a.iter().map(json_to_yaml).collect()),
        Value::Object(m) => Yaml::Hash(
            m.iter()
                .map(|(k, v)| (Yaml::Str(k.clone()), json_to_yaml(v)))
                .collect(),
        ),
    }
}

/// Reads `user.get_preference(:learning_mastery_gradebook_settings, course_id)`,
/// checking `user_preference_values` when `users.preferences[:learning_mastery_gradebook_settings] == :external`.
pub async fn load_lmgb_settings(
    pool: &canvas_db::PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Map<String, Value>, Fallback> {
    let prefs = db::user_preferences(pool, user_id).await?;
    let Some(raw) = prefs.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(Map::new());
    };
    let doc = yaml::decode(raw).map_err(|_| Fallback("users.preferences YAML decode"))?;
    let Some(outer) = doc.get("learning_mastery_gradebook_settings") else {
        return Ok(Map::new());
    };
    if matches!(outer, Yaml::Symbol(s) if s == "external") {
        let cid_str = course_id.to_string();
        let val_raw = db::user_preference_value(
            pool,
            user_id,
            "learning_mastery_gradebook_settings",
            &cid_str,
        )
        .await?;
        let Some(val_str) = val_raw.as_deref().filter(|s| !s.trim().is_empty()) else {
            return Ok(Map::new());
        };
        let vdoc = yaml::decode(val_str)
            .map_err(|_| Fallback("user_preference_values YAML decode"))?;
        return match yaml_to_json(&vdoc) {
            Some(Value::Object(m)) => Ok(m),
            Some(Value::Null) => Ok(Map::new()),
            _ => Err(Fallback("non-object lmgb settings preference")),
        };
    }
    let Some(entries) = outer.as_hash() else {
        return Ok(Map::new());
    };
    let cid_str = course_id.to_string();
    let found = entries.iter().find_map(|(k, v)| match k {
        Yaml::Int(n) if *n == course_id => Some(v),
        Yaml::Str(s) if s == &cid_str => Some(v),
        _ => None,
    });
    match found {
        None | Some(Yaml::Nil) => Ok(Map::new()),
        Some(v) => match yaml_to_json(v) {
            Some(Value::Object(m)) => Ok(m),
            _ => Err(Fallback("non-object lmgb settings preference")),
        },
    }
}

fn mark_lmgb_settings_external(prefs: Option<&str>) -> Result<Option<String>, Fallback> {
    let mut root_entries = match prefs.filter(|s| !s.trim().is_empty()) {
        Some(raw) => match yaml::decode(raw).map_err(|_| Fallback("users.preferences YAML decode"))? {
            Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => entries,
            Yaml::Nil => vec![],
            _ => return Err(Fallback("non-hash users.preferences")),
        },
        None => vec![],
    };
    if let Some((_, outer)) = root_entries.iter_mut().find(|(k, _)| {
        matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "learning_mastery_gradebook_settings")
    }) {
        if matches!(outer, Yaml::Symbol(s) if s == "external") {
            return Ok(None);
        }
        *outer = Yaml::Symbol("external".into());
    } else {
        root_entries.push((
            Yaml::Symbol("learning_mastery_gradebook_settings".into()),
            Yaml::Symbol("external".into()),
        ));
    }
    Ok(Some(yaml::encode(&Yaml::Hash(root_entries))))
}

async fn show_settings(call: Call, raw_course_id: String) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm
        .context_grants_any(&ctx, me, &["manage_grades", "view_all_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }
    if !perm
        .course_feature_enabled(course.id, "outcome_gradebook")
        .await?
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let user_id = me.ok_or(Fallback("no user for lmgb settings"))?.0;
    let pool = call.ctx.app.db.default_pool();
    let settings = load_lmgb_settings(pool, user_id, course.id).await?;
    Ok(call.json(json!({ "learning_mastery_gradebook_settings": Value::Object(settings) })))
}

fn param_to_setting_value(p: &Param) -> Option<Value> {
    match p {
        Param::Str(s) => Some(Value::String(s.clone())),
        Param::Bool(b) => Some(json!(b)),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                Some(json!(i))
            } else if let Ok(f) = s.parse::<f64>() {
                serde_json::Number::from_f64(f).map(Value::Number)
            } else {
                Some(Value::String(s.clone()))
            }
        }
        Param::Null => Some(Value::Null),
        _ => None,
    }
}

fn is_valid_bool_param(p: &Param) -> bool {
    match p {
        Param::Bool(_) => true,
        Param::Str(s) => s == "true" || s == "false",
        _ => false,
    }
}

async fn update_settings(call: Call, raw_course_id: String) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut perm = Perm::load(&call, scope_for_context(&ctx, me), &OutcomesRubricsScope::default()).await?;
    if !perm
        .context_grants_any(&ctx, me, &["manage_grades", "view_all_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }
    if !perm
        .course_feature_enabled(course.id, "outcome_gradebook")
        .await?
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    let Some(Param::Hash(incoming)) = call.params.value("learning_mastery_gradebook_settings") else {
        return Err(Fallback("missing learning_mastery_gradebook_settings param"));
    };

    const PERMITTED: &[&str] = &[
        "secondary_info_display",
        "show_students_with_no_results",
        "show_outcomes_with_no_results",
        "show_student_avatars",
        "show_unpublished_assignments",
        "name_display_format",
        "students_per_page",
        "score_display_format",
        "outcome_arrangement",
    ];

    let mut errors: Vec<String> = Vec::new();
    let mut permitted = Map::new();

    for &k in PERMITTED {
        if let Some(val) = incoming.get(k) {
            if let Some(jv) = param_to_setting_value(val) {
                permitted.insert(k.to_string(), jv);
            }
        }
    }

    if let Some(v) = incoming.get("secondary_info_display") {
        let ok = matches!(v, Param::Str(s) if VALID_SECONDARY_INFO.contains(&s.as_str()));
        if !ok {
            errors.push(format!(
                "Invalid secondary_info_display. Valid values are: {}",
                VALID_SECONDARY_INFO.join(", ")
            ));
        }
    }
    for &bkey in &[
        "show_outcomes_with_no_results",
        "show_students_with_no_results",
        "show_student_avatars",
        "show_unpublished_assignments",
    ] {
        if let Some(v) = incoming.get(bkey) {
            if !is_valid_bool_param(v) {
                let s = v.text().unwrap_or("");
                errors.push(format!("Invalid {bkey} ('{s}'). Valid values are: [true, false]"));
            }
        }
    }
    if let Some(v) = incoming.get("name_display_format") {
        let ok = matches!(v, Param::Str(s) if VALID_NAME_DISPLAY.contains(&s.as_str()));
        if !ok {
            let s = v.text().unwrap_or("");
            errors.push(format!(
                "Invalid name_display_format ('{s}'). Valid values are: {}",
                VALID_NAME_DISPLAY.join(", ")
            ));
        }
    }
    if let Some(v) = incoming.get("students_per_page") {
        let n = v.text().map(api::paginate::ruby_to_i).unwrap_or(0);
        if !VALID_STUDENTS_PER_PAGE.contains(&n) {
            let s = v.text().unwrap_or("");
            errors.push(format!(
                "Invalid students_per_page ('{s}'). Valid values are: 15, 30, 50, 100"
            ));
        }
    }
    if let Some(v) = incoming.get("score_display_format") {
        let ok = matches!(v, Param::Str(s) if VALID_SCORE_DISPLAY.contains(&s.as_str()));
        if !ok {
            let s = v.text().unwrap_or("");
            errors.push(format!(
                "Invalid score_display_format ('{s}'). Valid values are: {}",
                VALID_SCORE_DISPLAY.join(", ")
            ));
        }
    }
    if let Some(v) = incoming.get("outcome_arrangement") {
        let ok = matches!(v, Param::Str(s) if VALID_OUTCOME_ARRANGEMENT.contains(&s.as_str()));
        if !ok {
            let s = v.text().unwrap_or("");
            errors.push(format!(
                "Invalid outcome_arrangement ('{s}'). Valid values are: {}",
                VALID_OUTCOME_ARRANGEMENT.join(", ")
            ));
        }
    }

    if !errors.is_empty() {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({ "errors": errors }),
        )));
    }

    let user_id = me.ok_or(Fallback("no user for lmgb settings update"))?.0;
    let pool = call.ctx.app.db.default_pool();
    let mut current = load_lmgb_settings(pool, user_id, course.id).await?;
    for (k, v) in permitted {
        current.insert(k, v);
    }
    let val_yaml = yaml::encode(&json_to_yaml(&Value::Object(current.clone())));
    writes::upsert_user_preference_value(
        pool,
        user_id,
        "learning_mastery_gradebook_settings",
        &course.id.to_string(),
        &val_yaml,
    )
    .await?;
    let prefs = db::user_preferences(pool, user_id).await?;
    if let Some(encoded) = mark_lmgb_settings_external(prefs.as_deref()).map_err(crate::api::Fallback::after_write)? {
        writes::update_user_preferences(pool, user_id, &encoded, call.ctx.clock.now_naive()).await?;
    }
    Ok(call.json(json!({ "learning_mastery_gradebook_settings": Value::Object(current) })))
}

async fn show_user_details(call: Call, raw_course_id: String, raw_user_id: String) -> Outcome {
    let ctx = match load_context(&call, ScopeKind::Course, Some(&raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let course = ctx.course().unwrap();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let mut scope = scope_for_context(&ctx, me);
    let target_uid = parse_id(&raw_user_id)?;
    let pool = call.ctx.app.db.default_pool();

    let mut perm = Perm::load(&call, scope.clone(), &OutcomesRubricsScope::default()).await?;
    let can_view_all = perm
        .context_grants_any(&ctx, me, &["manage_grades", "view_all_grades"])
        .await?;

    if !can_view_all {
        let Some(me_id) = me else {
            return Ok(unauthorized(&call));
        };
        if target_uid != me_id.0 {
            return Ok(reject(
                &call,
                StatusCode::FORBIDDEN,
                "not authorized to read grades for specified user",
            ));
        }
        let visible_students =
            resolve_course_students(&call, &mut perm, &ctx, course.id, me, None).await?;
        if !visible_students.iter().any(|u| u.id == target_uid) {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "specified users not enrolled"));
        }
        // Check user is a student in course and enrollment grants read_grades
        let enrollments = db::course_user_enrollments(pool, course.id, &[target_uid]).await?;
        if enrollments.is_empty() {
            return Ok(reject(&call, StatusCode::BAD_REQUEST, "specified users not enrolled"));
        }
        scope.enrollments = enrollments.iter().map(|(eid, _)| *eid).collect();
        let mut perm2 = Perm::load(&call, scope, &OutcomesRubricsScope::default()).await?;
        let all_readable = perm2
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
        if !all_readable {
            return Ok(reject(
                &call,
                StatusCode::FORBIDDEN,
                "not authorized to read grades for specified users",
            ));
        }
    }

    if !db::user_exists(pool, target_uid).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    let sections = db::user_course_sections(pool, course.id, target_uid).await?;
    let last_login = db::user_last_login(pool, target_uid).await?;

    let sections_json: Vec<Value> = sections
        .into_iter()
        .map(|s| json!({ "id": s.id, "name": s.name }))
        .collect();

    Ok(call.json(json!({
        "course": {
            "name": course.name
        },
        "user": {
            "sections": sections_json,
            "last_login": opt_time(last_login)
        }
    })))
}
