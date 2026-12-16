//! Gradebook settings, filters, late policy, column order, assignment order,
//! and `change_gradebook_version`:
//! - `PUT /api/v1/courses/{course_id}/gradebook_settings`
//! - `GET/POST /api/v1/courses/{course_id}/gradebook_filters`
//! - `GET/PUT/DELETE /api/v1/courses/{course_id}/gradebook_filters/{id}`
//! - `GET/POST/PATCH /api/v1/courses/{id}/late_policy`
//! - `GET /courses/{course_id}/gradebook/change_gradebook_version`
//! - `POST /courses/{course_id}/gradebook/save_gradebook_column_order`
//! - `POST /courses/{course_id}/save_assignment_order`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::Value as Yaml;
use canvas_db::gradebook_rows::{self as db, GradebookFilterRow, LatePolicyRow};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perms, PrefSubKey, get_gradebook_settings_map, get_user_preference, global_id, json_to_yaml, load_course,
    not_found, param_to_bool, parse_id, render_json_unauthorized, set_user_preference, unauthorized,
};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

// ---------------------------------------------------------------------------
// PUT /api/v1/courses/{course_id}/gradebook_settings
// ---------------------------------------------------------------------------

pub async fn update_settings(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| handle_update_settings(call, course_id)).await
}

pub async fn update_settings_method_override(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let hdr = super::header_method_override(&req);
    api::serve_json(app, req, move |call| async move {
        match super::effective_post_override(&call, hdr).as_deref() {
            Some("put") | Some("patch") => handle_update_settings(call, course_id).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

fn num_to_json(s: &str) -> Value {
    if let Ok(i) = s.parse::<i64>() {
        json!(i)
    } else if let Ok(f) = s.parse::<f64>() {
        json!(f)
    } else {
        Value::String(s.to_string())
    }
}

fn param_to_json(p: &Param) -> Value {
    match p {
        Param::Null => Value::Null,
        Param::Bool(b) => json!(b),
        Param::Num(s) => num_to_json(s),
        Param::Str(s) => Value::String(s.clone()),
        Param::List(arr) => Value::Array(arr.iter().map(param_to_json).collect()),
        Param::Hash(map) => {
            let mut m = Map::new();
            for (k, v) in map {
                m.insert(k.clone(), param_to_json(v));
            }
            Value::Object(m)
        }
    }
}

fn nilify_strings(v: Value) -> Value {
    match v {
        Value::String(ref s) if s == "null" => Value::Null,
        Value::Object(m) => {
            let mut out = Map::new();
            for (k, val) in m {
                out.insert(k, nilify_strings(val));
            }
            Value::Object(out)
        }
        other => other,
    }
}

fn deep_merge_maps(target: &mut Map<String, Value>, source: Map<String, Value>) {
    for (k, v) in source {
        match (target.get_mut(&k), v) {
            (Some(Value::Object(dst)), Value::Object(src)) => deep_merge_maps(dst, src),
            (_, val) => {
                target.insert(k, val);
            }
        }
    }
}

fn is_valid_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'#') {
        return false;
    }
    let hex = &bytes[1..];
    (hex.len() == 3 || hex.len() == 6) && hex.iter().all(|b| b.is_ascii_hexdigit())
}

fn permit_scalar_array(p: &Param) -> Option<Value> {
    match p {
        Param::List(arr) => {
            let mut out = Vec::new();
            for item in arr {
                match item {
                    Param::Str(s) => out.push(Value::String(s.clone())),
                    Param::Num(s) => out.push(num_to_json(s)),
                    Param::Bool(b) => out.push(json!(b)),
                    Param::Null => out.push(Value::Null),
                    _ => {}
                }
            }
            Some(Value::Array(out))
        }
        _ => None,
    }
}

fn permit_scalar(p: &Param) -> Option<Value> {
    match p {
        Param::Str(s) => Some(Value::String(s.clone())),
        Param::Num(s) => Some(num_to_json(s)),
        Param::Bool(b) => Some(json!(b)),
        Param::Null => Some(Value::Null),
        _ => None,
    }
}

const PERMITTED_SCALAR_SETTINGS: &[&str] = &[
    "hide_assignment_group_totals",
    "hide_total",
    "show_concluded_enrollments",
    "show_inactive_enrollments",
    "show_unpublished_assignments",
    "show_suppressed_assignments",
    "show_separate_first_last_names",
    "student_column_display_as",
    "student_column_secondary_info",
    "sort_rows_by_column_id",
    "sort_rows_by_setting_key",
    "sort_rows_by_direction",
    "view_ungraded_as_zero",
    "view_hidden_grades_indicator",
    "view_status_for_colorblindness",
];

const PERMITTED_COLOR_KEYS: &[&str] = &[
    "late",
    "missing",
    "resubmitted",
    "dropped",
    "excused",
    "extended",
];

async fn handle_update_settings(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["manage_grades", "view_all_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    // `params.expect(gradebook_settings: [...])`
    let raw_settings = match call.params.require("gradebook_settings") {
        Ok(Param::Hash(h)) => h,
        // `expect` drops a non-hash value, then requires it
        Ok(_) => return Ok(call.error(crate::api::ApiError::param_missing("gradebook_settings"))),
        Err(e) => return Ok(call.error(e)),
    };

    let mut permitted_course = Map::new();
    let mut permitted_colors = Map::new();

    if let Some(Param::Hash(fc)) = raw_settings.get("filter_columns_by") {
        let mut m = Map::new();
        for key in [
            "context_module_id",
            "grading_period_id",
            "assignment_group_id",
            "submissions",
            "start_date",
            "end_date",
        ] {
            if let Some(v) = fc.get(key).and_then(permit_scalar) {
                m.insert(key.into(), v);
            }
        }
        for key in ["context_module_ids", "assignment_group_ids", "submission_filters"] {
            if let Some(v) = fc.get(key).and_then(permit_scalar_array) {
                m.insert(key.into(), v);
            }
        }
        permitted_course.insert("filter_columns_by".into(), Value::Object(m));
    }

    if let Some(Param::Hash(fr)) = raw_settings.get("filter_rows_by") {
        let mut m = Map::new();
        for key in ["section_id", "student_group_id"] {
            if let Some(v) = fr.get(key).and_then(permit_scalar) {
                m.insert(key.into(), v);
            }
        }
        for key in ["section_ids", "student_group_ids"] {
            if let Some(v) = fr.get(key).and_then(permit_scalar_array) {
                m.insert(key.into(), v);
            }
        }
        permitted_course.insert("filter_rows_by".into(), Value::Object(m));
    }

    if let Some(v) = raw_settings
        .get("selected_view_options_filters")
        .and_then(permit_scalar_array)
    {
        permitted_course.insert("selected_view_options_filters".into(), v);
    }

    if let Some(Param::Hash(ega)) = raw_settings.get("enter_grades_as") {
        let mut m = Map::new();
        for (k, v) in ega {
            if let Some(sv) = permit_scalar(v) {
                m.insert(k.clone(), sv);
            }
        }
        permitted_course.insert("enter_grades_as".into(), Value::Object(m));
    }

    for &key in PERMITTED_SCALAR_SETTINGS {
        if let Some(v) = raw_settings.get(key).and_then(permit_scalar) {
            permitted_course.insert(key.into(), v);
        }
    }

    if let Some(Param::Hash(colors)) = raw_settings.get("colors") {
        for &key in PERMITTED_COLOR_KEYS {
            if let Some(Param::Str(s)) = colors.get(key) {
                if is_valid_hex_color(s) {
                    permitted_colors.insert(key.into(), Value::String(s.clone()));
                }
            }
        }
    }

    let pool = call.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = global_id(shard, course.id);
    let now = call.ctx.clock.now_naive();

    let course_sub = PrefSubKey::Int(course_gid);
    let colors_sub = PrefSubKey::Str("colors".into());

    let mut course_settings = get_gradebook_settings_map(pool, login.user.id, &course_sub).await?;
    if let Value::Object(nilified) = nilify_strings(Value::Object(permitted_course)) {
        deep_merge_maps(&mut course_settings, nilified);
    }

    let mut color_settings = get_gradebook_settings_map(pool, login.user.id, &colors_sub).await?;
    deep_merge_maps(&mut color_settings, permitted_colors);

    let course_yaml = json_to_yaml(&Value::Object(course_settings.clone()));
    let colors_yaml = json_to_yaml(&Value::Object(color_settings.clone()));

    set_user_preference(pool, login.user.id, "gradebook_settings", &course_sub, Some(&course_yaml), now).await?;
    set_user_preference(pool, login.user.id, "gradebook_settings", &colors_sub, Some(&colors_yaml), now).await.map_err(crate::api::Fallback::after_write)?;

    let mut inner = Map::new();
    inner.insert(course.id.to_string(), Value::Object(course_settings));
    inner.insert("colors".into(), Value::Object(color_settings));
    Ok(call.json(json!({ "gradebook_settings": Value::Object(inner) })))
}

// ---------------------------------------------------------------------------
// GradebookFiltersApiController
// ---------------------------------------------------------------------------

fn filter_json(row: &GradebookFilterRow) -> Result<Value, Fallback> {
    let payload: Value = serde_json::from_str(&row.payload)
        .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
    let t = |dt: chrono::NaiveDateTime| api::json::time(dt.and_utc());
    Ok(json!({
        "gradebook_filter": {
            "id": row.id,
            "course_id": row.course_id,
            "user_id": row.user_id,
            "name": row.name,
            "payload": payload,
            "created_at": t(row.created_at),
            "updated_at": t(row.updated_at),
        }
    }))
}

pub async fn filters_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_filters_index(call, course_id)).await
}

async fn handle_filters_index(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(call.json(json!([])));
    };
    let pool = call.ctx.app.db.default_pool();
    let rows = db::list_gradebook_filters(pool, course.id, login.user.id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(filter_json(r)?);
    }
    Ok(call.json(Value::Array(out)))
}

pub async fn filters_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_filters_show(call, course_id, id)).await
}

async fn handle_filters_show(call: Call, raw_course_id: String, raw_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(not_found(&call));
    };
    let Some(fid) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(row) = db::find_gradebook_filter(pool, course.id, login.user.id, fid).await? else {
        return Ok(not_found(&call));
    };
    // Rails explicitly renders `status: :created` (201) in `GradebookFiltersApiController#show`!
    Ok(call.enc.render(StatusCode::CREATED, filter_json(&row)?))
}

pub async fn filters_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| handle_filters_create(call, course_id)).await
}

async fn handle_filters_create(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let gf_params = match call.params.require("gradebook_filter") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let name = match gf_params.get("name") {
        Some(Param::Str(s) | Param::Num(s)) => s.clone(),
        _ => String::new(),
    };
    let payload_val = gf_params.get("payload").map(param_to_json);

    let mut errors: Vec<(&str, &str, &str)> = Vec::new();
    match &payload_val {
        None | Some(Value::Null) => {
            errors.push(("payload", "can't be blank", "blank"));
        }
        Some(Value::Object(m)) if m.is_empty() => {
            errors.push(("payload", "can't be blank", "blank"));
        }
        Some(Value::Object(_)) => {}
        Some(_) => {
            errors.push(("payload", "must be a hash", "invalid"));
        }
    }
    if name.trim().is_empty() {
        errors.push(("name", "can't be blank", "blank"));
    } else if name.chars().count() > 255 {
        errors.push(("name", "is too long (maximum is 255 characters)", "too_long"));
    }
    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, super::ar_errors(&errors)));
    }

    let payload_str = serde_json::to_string(&payload_val.unwrap())
        .expect("a Value encodes");
    let pool = call.ctx.app.db.default_pool();
    let created = db::create_gradebook_filter(
        pool,
        course.id,
        login.user.id,
        &name,
        &payload_str,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(filter_json(&created).map_err(crate::api::Fallback::after_write)?))
}

pub async fn filters_update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        handle_filters_update(call, course_id, id)
    })
    .await
}

async fn handle_filters_update(call: Call, raw_course_id: String, raw_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(not_found(&call));
    };
    let Some(fid) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_gradebook_filter(pool, course.id, login.user.id, fid).await?
    else {
        return Ok(not_found(&call));
    };
    let gf_params = match call.params.require("gradebook_filter") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let name = match gf_params.get("name") {
        None => existing.name.clone(),
        Some(Param::Str(s) | Param::Num(s)) => s.clone(),
        Some(Param::Null) => String::new(),
        _ => existing.name.clone(),
    };
    let payload_val = match gf_params.get("payload") {
        None => serde_json::from_str::<Value>(&existing.payload)
            .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?,
        Some(p) => param_to_json(p),
    };

    let mut errors: Vec<(&str, &str, &str)> = Vec::new();
    match &payload_val {
        Value::Null => {
            errors.push(("payload", "can't be blank", "blank"));
        }
        Value::Object(m) if m.is_empty() => {
            errors.push(("payload", "can't be blank", "blank"));
        }
        Value::Object(_) => {}
        _ => {
            errors.push(("payload", "must be a hash", "invalid"));
        }
    }
    if name.trim().is_empty() {
        errors.push(("name", "can't be blank", "blank"));
    } else if name.chars().count() > 255 {
        errors.push(("name", "is too long (maximum is 255 characters)", "too_long"));
    }
    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, super::ar_errors(&errors)));
    }

    let payload_str = serde_json::to_string(&payload_val)
        .expect("a Value encodes");
    let updated = db::update_gradebook_filter(
        pool,
        existing.id,
        &name,
        &payload_str,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(filter_json(&updated).map_err(crate::api::Fallback::after_write)?))
}

pub async fn filters_destroy(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_filters_destroy(call, course_id, id)
    })
    .await
}

pub async fn filters_method_override(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let hdr = super::header_method_override(&req);
    api::serve_json(app, req, move |call| async move {
        match super::effective_post_override(&call, hdr).as_deref() {
            Some("put") | Some("patch") => handle_filters_update(call, course_id, id).await,
            Some("delete") => handle_filters_destroy(call, course_id, id).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

async fn handle_filters_destroy(call: Call, raw_course_id: String, raw_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(not_found(&call));
    };
    let Some(fid) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_gradebook_filter(pool, course.id, login.user.id, fid).await?
    else {
        return Ok(not_found(&call));
    };
    db::delete_gradebook_filter(pool, existing.id).await?;
    Ok(call.json(filter_json(&existing).map_err(crate::api::Fallback::after_write)?))
}

// ---------------------------------------------------------------------------
// LatePolicyController (`GET/POST/PATCH /api/v1/courses/{id}/late_policy`)
// ---------------------------------------------------------------------------

fn late_policy_json(lp: &LatePolicyRow) -> Value {
    json!({
        "late_policy": {
            "id": lp.id.to_string(),
            "missing_submission_deduction_enabled": lp.missing_submission_deduction_enabled,
            "missing_submission_deduction": lp.missing_submission_deduction,
            "late_submission_deduction_enabled": lp.late_submission_deduction_enabled,
            "late_submission_deduction": lp.late_submission_deduction,
            "late_submission_interval": lp.late_submission_interval,
            "late_submission_minimum_percent_enabled": lp.late_submission_minimum_percent_enabled,
            "late_submission_minimum_percent": lp.late_submission_minimum_percent,
        }
    })
}

pub async fn late_policy_show(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_late_policy_show(call, id)).await
}

async fn handle_late_policy_show(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, me, &["manage_grades", "view_all_grades"])
        .await?
    {
        return Ok(render_json_unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(lp) = db::find_late_policy(pool, course.id).await? else {
        return Ok(not_found(&call));
    };
    Ok(call.json(late_policy_json(&lp)))
}

pub async fn late_policy_create(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let hdr = super::header_method_override(&req);
    api::serve_json(app, req, move |call| async move {
        match super::effective_post_override(&call, hdr).as_deref() {
            Some("patch") | Some("put") => handle_late_policy_update(call, id).await,
            Some(_) => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
            None => handle_late_policy_create(call, id).await,
        }
    })
    .await
}

/// A `late_policy` percentage as `LatePolicy`'s validations judge it:
/// `presence`, then `numericality: { greater_than_or_equal_to: 0,
/// less_than_or_equal_to: 100 }` on a `numeric(5,2)` column.
#[derive(Clone, Copy)]
enum Pct {
    Ok(f64),
    /// `""`: `can't be blank`, then `is not a number`
    Blank,
    NotNumber,
    Low,
    High,
}

/// [`Pct`] for `param` (`default` when absent). Only forms whose Rails
/// answer is certain are judged: a plain decimal with at most two places
/// (the column's scale truncates nothing), or ASCII letters; anything else
/// in range is taken as before, and out of range goes to Rails.
fn late_policy_pct(param: Option<&Param>, default: f64) -> Result<Pct, Fallback> {
    let text = match param {
        None => return Ok(Pct::Ok(default)),
        Some(Param::Null) => return Ok(Pct::Blank),
        Some(Param::Bool(_)) => return Ok(Pct::NotNumber),
        Some(Param::Str(s)) if s.trim().is_empty() => return Ok(Pct::Blank),
        Some(Param::Str(s) | Param::Num(s)) => s.trim(),
        // `permit(...)` drops nested Hash/Array values -> nil -> default
        Some(_) => return Ok(Pct::Ok(default)),
    };
    let Some(v) = text.parse::<f64>().ok().filter(|v| v.is_finite()) else {
        return Ok(Pct::NotNumber);
    };
    let rounded = (v * 100.0).round() / 100.0;
    if rounded < 0.0 {
        Ok(Pct::Low)
    } else if rounded > 100.0 {
        Ok(Pct::High)
    } else {
        Ok(Pct::Ok(rounded))
    }
}

/// `LatePolicy`'s validations in Rails' order (every `presence`, every
/// `numericality`, then the interval's `presence` and `inclusion`), as
/// `render json: late_policy.errors, status: :unprocessable_content`.
/// `None` when they pass.
fn late_policy_errors(pcts: [(&'static str, Pct); 3], interval: Option<&Param>) -> Result<Option<Value>, Fallback> {
    let mut errors: Vec<api::error::RecordError> = Vec::new();
    for (name, p) in pcts {
        if matches!(p, Pct::Blank) {
            errors.push((name, "can't be blank", "blank"));
        }
    }
    for (name, p) in pcts {
        match p {
            Pct::Ok(_) => {}
            Pct::Blank | Pct::NotNumber => errors.push((name, "is not a number", "not_a_number")),
            Pct::Low => errors.push((name, "must be greater than or equal to 0", "greater_than_or_equal_to")),
            Pct::High => errors.push((name, "must be less than or equal to 100", "less_than_or_equal_to")),
        }
    }
    match interval {
        None => {}
        Some(Param::Str(s)) if s == "day" || s == "hour" => {}
        Some(Param::Null) => {
            errors.push(("late_submission_interval", "can't be blank", "blank"));
            errors.push(("late_submission_interval", "is not included in the list", "inclusion"));
        }
        Some(Param::Str(s)) if s.trim().is_empty() => {
            errors.push(("late_submission_interval", "can't be blank", "blank"));
            errors.push(("late_submission_interval", "is not included in the list", "inclusion"));
        }
        Some(Param::Str(_) | Param::Num(_) | Param::Bool(_)) => {
            errors.push(("late_submission_interval", "is not included in the list", "inclusion"));
        }
        // `permit(...)` drops non-scalar values -> unchanged/default
        Some(_) => {}
    }
    Ok((!errors.is_empty()).then(|| api::error::record_errors(&errors)))
}

async fn handle_late_policy_create(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let language = canvas_db::api_find::course_locale(call.ctx.app.db.default_pool(), course.id).await?;
    api::locale::select(&call.ctx, api::locale::Context::Course(language.as_deref(), course.account_id)).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perms = Perms::load(&call, &course).await?;
    if !perms.grants_course(course.id, me, "manage_grades").await? {
        return Ok(render_json_unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    if db::find_late_policy(pool, course.id).await?.is_some() {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({
                "status": "bad_request",
                "errors": [{ "message": "only one late policy per course is allowed" }]
            }),
        ));
    }

    let lp = match call.params.require("late_policy") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let missing_enabled = lp
        .get("missing_submission_deduction_enabled")
        .is_some_and(param_to_bool);
    let late_enabled = lp
        .get("late_submission_deduction_enabled")
        .is_some_and(param_to_bool);
    let min_enabled = lp
        .get("late_submission_minimum_percent_enabled")
        .is_some_and(param_to_bool);

    // If the course is published and has published assignments AND either deduction is enabled,
    // Rails `after_save :update_late_submissions` runs `LatePolicyApplicator.for_course(course)`
    // inline in test mode (`delay_if_production`), which mutates submissions + recomputes scores!
    let course_published = matches!(course.workflow_state.as_str(), "available" | "completed");
    let run_applicator = course_published
        && (missing_enabled || late_enabled)
        && db::course_has_published_assignments(pool, course.id).await?;

    let missing = late_policy_pct(lp.get("missing_submission_deduction"), 100.0)?;
    let late = late_policy_pct(lp.get("late_submission_deduction"), 0.0)?;
    let min = late_policy_pct(lp.get("late_submission_minimum_percent"), 0.0)?;
    let pcts = [("late_submission_minimum_percent", min), ("missing_submission_deduction", missing), ("late_submission_deduction", late)];
    if let Some(errors) = late_policy_errors(pcts, lp.get("late_submission_interval"))? {
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, errors));
    }
    let [(_, Pct::Ok(min_percent)), (_, Pct::Ok(missing_deduction)), (_, Pct::Ok(late_deduction))] = pcts else {
        unreachable!("late_policy_errors passed every percentage")
    };
    let late_interval = match lp.get("late_submission_interval") {
        Some(Param::Str(s)) => s.as_str(),
        _ => "day",
    };

    let now = call.ctx.clock.now_naive();
    let created = db::create_late_policy(
        pool,
        course.id,
        course.root_account_id,
        missing_enabled,
        missing_deduction,
        late_enabled,
        late_deduction,
        late_interval,
        min_enabled,
        min_percent,
        now,
    )
    .await?;
    if run_applicator {
        let _ = canvas_db::submissions_grading::late_policy_applicator_for_course(
            pool,
            course.id,
            &[],
            now,
        )
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    }

    Ok(call.enc.render(StatusCode::CREATED, late_policy_json(&created)))
}

pub async fn late_policy_update(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| handle_late_policy_update(call, id)).await
}

async fn handle_late_policy_update(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let language = canvas_db::api_find::course_locale(call.ctx.app.db.default_pool(), course.id).await?;
    api::locale::select(&call.ctx, api::locale::Context::Course(language.as_deref(), course.account_id)).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perms = Perms::load(&call, &course).await?;
    if !perms.grants_course(course.id, me, "manage_grades").await? {
        return Ok(render_json_unauthorized(&call));
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_late_policy(pool, course.id).await? else {
        return Ok(not_found(&call));
    };
    let lp = match call.params.require("late_policy") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let missing_enabled = lp
        .get("missing_submission_deduction_enabled")
        .map(param_to_bool)
        .unwrap_or(existing.missing_submission_deduction_enabled);
    let late_enabled = lp
        .get("late_submission_deduction_enabled")
        .map(param_to_bool)
        .unwrap_or(existing.late_submission_deduction_enabled);
    let min_enabled = lp
        .get("late_submission_minimum_percent_enabled")
        .map(param_to_bool)
        .unwrap_or(existing.late_submission_minimum_percent_enabled);
    let missing = late_policy_pct(lp.get("missing_submission_deduction"), existing.missing_submission_deduction)?;
    let late = late_policy_pct(lp.get("late_submission_deduction"), existing.late_submission_deduction)?;
    let min = late_policy_pct(lp.get("late_submission_minimum_percent"), existing.late_submission_minimum_percent)?;
    let pcts = [("late_submission_minimum_percent", min), ("missing_submission_deduction", missing), ("late_submission_deduction", late)];
    if let Some(errors) = late_policy_errors(pcts, lp.get("late_submission_interval"))? {
        return Ok(call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, errors));
    }
    let [(_, Pct::Ok(min_percent)), (_, Pct::Ok(missing_deduction)), (_, Pct::Ok(late_deduction))] = pcts else {
        unreachable!("late_policy_errors passed every percentage")
    };
    let late_interval = match lp.get("late_submission_interval") {
        Some(Param::Str(s)) => s.as_str(),
        _ => existing.late_submission_interval.as_str(),
    };

    let attrs_changed = late_enabled != existing.late_submission_deduction_enabled
        || (late_deduction - existing.late_submission_deduction).abs() > 1e-9
        || late_interval != existing.late_submission_interval
        || min_enabled != existing.late_submission_minimum_percent_enabled
        || (min_percent - existing.late_submission_minimum_percent).abs() > 1e-9
        || missing_enabled != existing.missing_submission_deduction_enabled;

    let course_published = matches!(course.workflow_state.as_str(), "available" | "completed");
    let run_applicator = attrs_changed
        && course_published
        && (missing_enabled || late_enabled)
        && db::course_has_published_assignments(pool, course.id).await?;

    let now = call.ctx.clock.now_naive();
    db::update_late_policy(
        pool,
        existing.id,
        missing_enabled,
        missing_deduction,
        late_enabled,
        late_deduction,
        late_interval,
        min_enabled,
        min_percent,
        now,
    )
    .await?;
    if run_applicator {
        let _ = canvas_db::submissions_grading::late_policy_applicator_for_course(
            pool,
            course.id,
            &[],
            now,
        )
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    }

    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook/change_gradebook_version (797 reqs!)
// ---------------------------------------------------------------------------

pub async fn change_gradebook_version(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_change_gradebook_version(call, course_id)
    })
    .await
}

async fn handle_change_gradebook_version(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Err(Fallback::LOGIN_REQUIRED);
    };

    let pool = call.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = global_id(shard, course.id);
    let now = call.ctx.clock.now_naive();

    // `update_preferred_gradebook_view!("gradebook")`
    let course_sub = PrefSubKey::Int(course_gid);
    let mut settings = get_gradebook_settings_map(pool, login.user.id, &course_sub).await?;
    settings.insert("gradebook_view".into(), Value::String("gradebook".into()));
    let settings_yaml = json_to_yaml(&Value::Object(settings));
    set_user_preference(
        pool,
        login.user.id,
        "gradebook_settings",
        &course_sub,
        Some(&settings_yaml),
        now,
    )
    .await?;

    // `@current_user.set_preference(:gradebook_version, params[:version])`
    let version = call.params.get("version").map(|s| Yaml::Str(s.to_string()));
    set_user_preference(
        pool,
        login.user.id,
        "gradebook_version",
        &PrefSubKey::None,
        version.as_ref(),
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;

    let location = format!("{}/courses/{}/gradebook", call.origin, course.id);
    Ok(crate::redirect::found(&location))
}

// ---------------------------------------------------------------------------
// POST /courses/{course_id}/gradebook/save_gradebook_column_order (28 reqs)
// ---------------------------------------------------------------------------

pub async fn save_gradebook_column_order(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        handle_save_gradebook_column_order(call, course_id)
    })
    .await
}

async fn handle_save_gradebook_column_order(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["manage_grades", "view_all_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let order_map = match call.params.value("column_order") {
        Some(Param::Hash(m)) => m,
        None | Some(Param::Null) => return Err(Fallback::nil_method("to_unsafe_h")),
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };

    let order_json = param_to_json(&Param::Hash(order_map.clone()));
    let order_yaml = json_to_yaml(&order_json);

    let pool = call.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = global_id(shard, course.id);
    let now = call.ctx.clock.now_naive();

    set_user_preference(
        pool,
        login.user.id,
        "gradebook_column_order",
        &PrefSubKey::Int(course_gid),
        Some(&order_yaml),
        now,
    )
    .await?;

    Ok(call.json(Value::Null))
}

// ---------------------------------------------------------------------------
// POST /courses/{course_id}/gradebook/change_gradebook_column_size
// ---------------------------------------------------------------------------

pub async fn change_gradebook_column_size(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    crate::routes::grading_content::serve_web(app, req, true, move |call| {
        handle_change_gradebook_column_size(call, course_id)
    })
    .await
}

/// `UserPreferenceValue::SHARED_GRADEBOOK_COLUMNS`
const SHARED_GRADEBOOK_COLUMNS: &[&str] = &["student", "secondary_identifier", "total_grade"];

async fn handle_change_gradebook_column_size(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["manage_grades", "view_all_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }
    let column_id = match call.params.value("column_id") {
        Some(Param::Str(s) | Param::Num(s)) => s.clone(),
        Some(Param::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    let column_size_yaml = match call.params.value("column_size") {
        None | Some(Param::Null) => Yaml::Nil,
        Some(Param::Str(s)) => Yaml::Str(s.clone()),
        Some(Param::Num(s)) => s
            .parse::<i64>()
            .map(Yaml::Int)
            .or_else(|_| s.parse::<f64>().map(Yaml::Float))
            .unwrap_or_else(|_| Yaml::Str(s.clone())),
        Some(Param::Bool(b)) => Yaml::Bool(*b),
        Some(other) => json_to_yaml(&param_to_json(other)),
    };

    let pool = call.ctx.app.db.default_pool();
    let sub_key = if SHARED_GRADEBOOK_COLUMNS.contains(&column_id.as_str()) {
        PrefSubKey::Str("shared".into())
    } else {
        let shard = canvas_db::default_shard_id(pool).await?;
        PrefSubKey::Int(global_id(shard, course.id))
    };
    let (mut sizes, indifferent) =
        match get_user_preference(pool, login.user.id, "gradebook_column_size", &sub_key).await? {
            None | Some(Yaml::Nil) | Some(Yaml::Bool(false)) => (Vec::new(), false),
            Some(Yaml::Hash(entries)) => (entries, false),
            Some(Yaml::HashWithIndifferentAccess(entries)) => (entries, true),
            Some(_) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    "undefined method '[]=' for gradebook_column_size".into(),
                ));
            }
        };
    // `size_hash[params[:column_id]] = params[:column_size]`
    match sizes.iter_mut().find(|(k, _)| matches!(k, Yaml::Str(s) if s == &column_id)) {
        Some((_, v)) => *v = column_size_yaml,
        None => sizes.push((Yaml::Str(column_id), column_size_yaml)),
    }
    let now = call.ctx.clock.now_naive();
    let value = if indifferent { Yaml::HashWithIndifferentAccess(sizes) } else { Yaml::Hash(sizes) };
    set_user_preference(pool, login.user.id, "gradebook_column_size", &sub_key, Some(&value), now).await?;
    Ok(call.json(Value::Null))
}

// ---------------------------------------------------------------------------
// POST /courses/{course_id}/save_assignment_order (9 reqs)
// ---------------------------------------------------------------------------

pub async fn save_assignment_order(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        handle_save_assignment_order(call, course_id)
    })
    .await
}

async fn handle_save_assignment_order(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(login.user.id), "read")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let Some(raw_order) = call.params.get("assignment_order") else {
        return Err(Fallback::parameter_missing_at(
            crate::page::error_pages::ErrorAt::new("Course", course.id, Some("grades")),
        ));
    };
    let order_sym = match raw_order {
        "due_at" => "due_at",
        "title" => "title",
        "module" => "module",
        "assignment_group" => "assignment_group",
        _ => "due_at",
    };

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    set_user_preference(
        pool,
        login.user.id,
        "course_grades_assignment_order",
        &PrefSubKey::Int(course.id),
        Some(&Yaml::Symbol(order_sym.to_string())),
        now,
    )
    .await?;

    let location = format!("{}/courses/{}/grades", call.origin, course.id);
    Ok(crate::redirect::found(&location))
}
