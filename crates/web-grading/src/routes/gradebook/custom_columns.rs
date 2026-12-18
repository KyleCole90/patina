//! `CustomGradebookColumnsApiController` and `CustomGradebookColumnDataApiController`.
//! - `GET/POST /api/v1/courses/{course_id}/custom_gradebook_columns`
//! - `PUT/DELETE /api/v1/courses/{course_id}/custom_gradebook_columns/{id}`
//! - `POST /api/v1/courses/{course_id}/custom_gradebook_columns/reorder`
//! - `GET /api/v1/courses/{course_id}/custom_gradebook_columns/{id}/data`
//! - `PUT /api/v1/courses/{course_id}/custom_gradebook_columns/{id}/data/{user_id}`
//! - `PUT /api/v1/courses/{course_id}/custom_gradebook_column_data`

use std::collections::HashSet;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::RubyValue;
use canvas_db::gradebook_rows::{self as db, CustomColumnDatumRow, CustomColumnRow};
use canvas_jobs::ruby::{self, RubyJob};
use serde_json::{Value, json};

use super::{
    Outcome, Perms, load_course, not_found, param_to_bool, parse_id, progress_json,
    str_to_bool, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

/// `GradebookImporter::GRADEBOOK_IMPORTER_RESERVED_NAMES` (`lib/gradebook_importer.rb:491`).
const RESERVED_COLUMN_NAMES: &[&str] = &[
    "Student",
    "LastName",
    "FirstName",
    "ID",
    "SIS User ID",
    "SIS Login ID",
    "Section",
    "Integration ID",
    "Root Account",
];

pub(super) fn custom_column_json(col: &CustomColumnRow) -> Value {
    json!({
        "id": col.id,
        "title": col.title,
        "position": col.position,
        "teacher_notes": col.teacher_notes,
        "read_only": col.read_only,
        "hidden": col.workflow_state == "hidden",
    })
}

fn custom_datum_json(d: &CustomColumnDatumRow) -> Value {
    json!({
        "user_id": d.user_id,
        "content": d.content,
    })
}

// ---------------------------------------------------------------------------
// CustomGradebookColumnsApiController
// ---------------------------------------------------------------------------

pub async fn index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_index(call, course_id)).await
}

async fn handle_index(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let include_hidden = str_to_bool(call.params.get("include_hidden"));
    let pool = call.ctx.app.db.default_pool();
    let cols = db::list_custom_columns(pool, course.id, include_hidden).await?;
    let Some(page) = Page::from_params(&call.params, cols.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let body = Value::Array(page.slice(&cols).iter().map(custom_column_json).collect());
    let base = format!(
        "{}/api/v1/courses/{}/custom_gradebook_columns",
        call.origin, canvas_core::id::GlobalId(course.id).to_param()
    );
    Ok(api::with_link(
        call.json(body),
        &page.link_header(&base, &call.params),
    ))
}

pub async fn create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| handle_create(call, course_id)).await
}

async fn handle_create(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    // `column_params` runs before `update_column`'s authorization
    let col_params = match call.params.require("column") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let title = col_params
        .get("title")
        .and_then(|v| match v {
            Param::Str(s) | Param::Num(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_default();

    let mut errors: Vec<(&str, &str, &str)> = Vec::new();
    if title.trim().is_empty() {
        errors.push(("title", "can't be blank", "blank"));
    } else if title.chars().count() > 255 {
        errors.push(("title", "is too long (maximum is 255 characters)", "too_long"));
    } else if RESERVED_COLUMN_NAMES.contains(&title.as_str()) {
        errors.push(("title", "cannot use gradebook importer reserved names", "exclusion"));
    }

    let teacher_notes = match col_params.get("teacher_notes") {
        None => false,
        Some(Param::Null) => {
            errors.push(("teacher_notes", "teacher_notes must be true or false", "inclusion"));
            false
        }
        Some(v) => param_to_bool(v),
    };

    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, super::ar_errors(&errors)));
    }

    let position = col_params.get("position").and_then(|v| match v {
        Param::Str(s) | Param::Num(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    });
    let hidden = col_params.get("hidden").is_some_and(param_to_bool);
    let workflow_state = if hidden { "hidden" } else { "active" };
    let read_only = col_params.get("read_only").is_some_and(param_to_bool);

    let pool = call.ctx.app.db.default_pool();
    let created = db::create_custom_column(
        pool,
        course.id,
        course.root_account_id,
        &title,
        position,
        workflow_state,
        teacher_notes,
        read_only,
        call.ctx.clock.now_naive(),
    )
    .await?;

    Ok(call.json(custom_column_json(&created)))
}

pub async fn update(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| handle_update(call, course_id, id)).await
}

pub async fn column_method_override(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let hdr = super::header_method_override(&req);
    api::serve_json(app, req, move |call| async move {
        match super::effective_post_override(&call, hdr).as_deref() {
            Some("put") | Some("patch") => handle_update(call, course_id, id).await,
            Some("delete") => handle_destroy(call, course_id, id).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

async fn handle_update(call: Call, raw_course_id: String, raw_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let Some(col_id) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_custom_column(pool, course.id, col_id, true).await? else {
        return Ok(not_found(&call));
    };

    // `column_params` runs before `update_column`'s authorization
    let col_params = match call.params.require("column") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let title = match col_params.get("title") {
        None => existing.title.clone(),
        Some(Param::Str(s) | Param::Num(s)) => s.clone(),
        Some(Param::Null) => String::new(),
        _ => existing.title.clone(),
    };
    let mut errors: Vec<(&str, &str, &str)> = Vec::new();
    if title.trim().is_empty() {
        errors.push(("title", "can't be blank", "blank"));
    } else if title.chars().count() > 255 {
        errors.push(("title", "is too long (maximum is 255 characters)", "too_long"));
    } else if RESERVED_COLUMN_NAMES.contains(&title.as_str()) {
        errors.push(("title", "cannot use gradebook importer reserved names", "exclusion"));
    }

    let teacher_notes = match col_params.get("teacher_notes") {
        None => existing.teacher_notes,
        Some(Param::Null) => {
            errors.push(("teacher_notes", "teacher_notes must be true or false", "inclusion"));
            false
        }
        Some(v) => param_to_bool(v),
    };
    if !errors.is_empty() {
        return Ok(call.enc.render(StatusCode::BAD_REQUEST, super::ar_errors(&errors)));
    }

    let position = col_params
        .get("position")
        .and_then(|v| match v {
            Param::Str(s) | Param::Num(s) => s.trim().parse::<i32>().ok(),
            _ => None,
        })
        .unwrap_or(existing.position);
    let workflow_state = match col_params.get("hidden") {
        Some(v) => {
            if param_to_bool(v) {
                "hidden"
            } else {
                "active"
            }
        }
        None => existing.workflow_state.as_str(),
    };
    let read_only = col_params
        .get("read_only")
        .map(param_to_bool)
        .unwrap_or(existing.read_only);

    let updated = db::update_custom_column(
        pool,
        existing.id,
        &title,
        position,
        workflow_state,
        teacher_notes,
        read_only,
        call.ctx.clock.now_naive(),
    )
    .await?;

    Ok(call.json(custom_column_json(&updated)))
}

pub async fn destroy(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_destroy(call, course_id, id)).await
}

async fn handle_destroy(call: Call, raw_course_id: String, raw_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let Some(col_id) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(existing) = db::find_custom_column(pool, course.id, col_id, true).await? else {
        return Ok(not_found(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let deleted = db::soft_delete_custom_column(pool, existing.id, call.ctx.clock.now_naive()).await?;
    Ok(call.json(custom_column_json(&deleted)))
}

pub async fn reorder(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| handle_reorder(call, course_id)).await
}

async fn handle_reorder(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    if call.ctx.login.is_none() {
        return Ok(unauthorized(&call));
    }
    // Note: Rails `CustomGradebookColumnsApiController#reorder` only runs `require_context, require_user`,
    // matching `app/controllers/custom_gradebook_columns_api_controller.rb:150`.
    let mut order_ids = Vec::new();
    match call.params.value("order") {
        Some(Param::List(items)) => {
            for item in items {
                match item {
                    Param::Str(s) | Param::Num(s) => {
                        if let Ok(n) = s.trim().parse::<i64>() {
                            order_ids.push(n);
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(Param::Str(s)) => {
            for part in s.split(',') {
                if let Ok(n) = part.trim().parse::<i64>() {
                    order_ids.push(n);
                }
            }
        }
        None => {}
        Some(other) => return Err(Fallback::no_method_on("each", other)),
    }

    let pool = call.ctx.app.db.default_pool();
    db::reorder_custom_columns(pool, course.id, &order_ids, call.ctx.clock.now_naive()).await?;
    Ok(call.json(json!({})))
}

// ---------------------------------------------------------------------------
// CustomGradebookColumnDataApiController
// ---------------------------------------------------------------------------

pub async fn data_index(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_data_index(call, course_id, id)).await
}

async fn handle_data_index(call: Call, raw_course_id: String, raw_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let Some(col_id) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let include_hidden = str_to_bool(call.params.get("include_hidden"));
    let pool = call.ctx.app.db.default_pool();
    let Some(col) = db::find_custom_column(pool, course.id, col_id, include_hidden).await? else {
        return Ok(not_found(&call));
    };

    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let vis = perms.visibility_filter(pool, course.id, login.user.id).await?;
    let allowed_ids = db::visible_student_user_ids(pool, course.id, true, true, &vis).await?;
    let data = db::list_custom_column_data(pool, col.id, &allowed_ids).await?;

    let Some(page) = Page::from_params(&call.params, data.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let body = Value::Array(page.slice(&data).iter().map(custom_datum_json).collect());
    let base = format!(
        "{}/api/v1/courses/{}/custom_gradebook_columns/{}/data",
        call.origin, canvas_core::id::GlobalId(course.id).to_param(), canvas_core::id::GlobalId(col.id).to_param()
    );
    Ok(api::with_link(
        call.json(body),
        &page.link_header(&base, &call.params),
    ))
}

pub async fn data_update(
    State(app): State<AppState>,
    Path((course_id, id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        handle_data_update(call, course_id, id, user_id)
    })
    .await
}

pub async fn data_update_method_override(
    State(app): State<AppState>,
    Path((course_id, id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let hdr = super::header_method_override(&req);
    api::serve_json(app, req, move |call| async move {
        match super::effective_post_override(&call, hdr).as_deref() {
            Some("put") | Some("patch") => handle_data_update(call, course_id, id, user_id).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

async fn handle_data_update(
    call: Call,
    raw_course_id: String,
    raw_id: String,
    raw_user_id: String,
) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let Some(col_id) = parse_id(&raw_id) else {
        return Ok(not_found(&call));
    };
    let Some(target_uid) = parse_id(&raw_user_id) else {
        return Ok(not_found(&call));
    };

    let pool = call.ctx.app.db.default_pool();
    let mut perms = Perms::load(&call, &course).await?;
    // Check visible student FIRST, matching Rails lines 82-83 (`raise RecordNotFound unless user`)
    let vis = perms.visibility_filter(pool, course.id, login.user.id).await?;
    let allowed_ids = db::visible_student_user_ids(pool, course.id, true, true, &vis).await?;
    if !allowed_ids.contains(&target_uid) {
        return Ok(not_found(&call));
    }

    let Some(col) = db::find_custom_column(pool, course.id, col_id, true).await? else {
        return Ok(not_found(&call));
    };

    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let cd_params = match call.params.require("column_data") {
        Ok(Param::Hash(h)) => h,
        Ok(other) => return Err(Fallback::no_method_on("permit", other)),
        Err(e) => return Ok(call.error(e)),
    };

    let content = match cd_params.get("content") {
        None | Some(Param::Null) => None,
        Some(Param::Str(s) | Param::Num(s)) => Some(s.clone()),
        Some(Param::Bool(b)) => Some(b.to_string()),
        // `params.require(:column_data).permit(:content)` drops non-scalar values -> nil
        _ => None,
    };

    // `find_or_initialize_by(user_id: user.id)` on another shard's column
    // keeps the login-relative integer untranslated
    let untranslated = canvas_core::id::GlobalId(course.id).shard() != 0;
    let content_non_empty = content.as_deref().filter(|c| !c.trim().is_empty());
    let Some(content_str) = content_non_empty else {
        db::delete_custom_column_datum(pool, col.id, target_uid, untranslated).await?;
        return Ok(call.json(json!({
            "user_id": target_uid,
            "content": content,
        })));
    };
    if content_str.chars().count() > 255 {
        return Ok(call.json(json!({
            "content": ["is too long (maximum is 255 characters)"]
        })));
    }

    let saved = db::upsert_custom_column_datum(
        pool,
        col.id,
        target_uid,
        untranslated,
        &content_str,
        course.root_account_id,
        call.ctx.clock.now_naive(),
    )
    .await?;

    Ok(call.json(custom_datum_json(&saved)))
}

pub async fn data_bulk_update(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(x) => x,
        Err(res) => return res,
    };
    api::serve_json(app, req, move |call| handle_data_bulk_update(call, course_id, raw)).await
}

pub async fn data_bulk_update_method_override(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let hdr = super::header_method_override(&req);
    let (req, raw) = match crate::routes::raw_request::RawRequest::split(req).await {
        Ok(x) => x,
        Err(res) => return res,
    };
    api::serve_json(app, req, move |call| async move {
        match super::effective_post_override(&call, hdr).as_deref() {
            Some("put") | Some("patch") => handle_data_bulk_update(call, course_id, raw).await,
            _ => Err(Fallback::method_override_or_no_route(call.params.get("_method"))),
        }
    })
    .await
}

async fn handle_data_bulk_update(call: Call, raw_course_id: String, raw: crate::routes::raw_request::RawRequest) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };

    // `params.permit(column_data: %i[...])` drops non-hash entries
    let entries: Vec<&Param> = match call.params.value("column_data") {
        Some(Param::List(arr)) => arr.iter().filter(|p| matches!(p, Param::Hash(_))).collect(),
        _ => vec![],
    };
    if entries.is_empty() {
        // `raise ActionController::BadRequest`: an ErrorReport and its id
        return raw.bad_request(&call, "evaluate", "ActionController::BadRequest", Some(("Course", course.id))).await;
    }

    struct BulkEntry {
        column_id_raw: String,
        user_id_raw: String,
        content: String,
    }

    let mut parsed = Vec::with_capacity(entries.len());
    let mut col_ids_set = HashSet::new();
    let mut user_ids = Vec::with_capacity(entries.len());

    for item in entries {
        let Param::Hash(map) = item else {
            unreachable!("filtered to hashes above");
        };
        let col_raw = match map.get("column_id") {
            Some(Param::Str(s) | Param::Num(s)) => s.clone(),
            _ => {
                return Err(Fallback::raised(
                    "KeyError",
                    "key not found: \"column_id\"".into(),
                ));
            }
        };
        let Ok(col_id) = col_raw.trim().parse::<i64>() else {
            return Ok(not_found(&call));
        };
        let uid_raw = match map.get("user_id") {
            Some(Param::Str(s) | Param::Num(s)) => s.clone(),
            _ => {
                return Err(Fallback::raised(
                    "KeyError",
                    "key not found: \"user_id\"".into(),
                ));
            }
        };
        let uid = uid_raw.trim().parse::<i64>().unwrap_or(0);
        let content = match map.get("content") {
            None | Some(Param::Null) => String::new(),
            Some(Param::Str(s) | Param::Num(s)) => s.clone(),
            Some(Param::Bool(b)) => b.to_string(),
            // `params.permit(column_data: %i[...])` drops non-scalar values
            _ => String::new(),
        };
        col_ids_set.insert(col_id);
        user_ids.push(uid);
        parsed.push(BulkEntry {
            column_id_raw: col_raw,
            user_id_raw: uid_raw,
            content,
        });
    }

    let col_ids: Vec<i64> = col_ids_set.into_iter().collect();
    let pool = call.ctx.app.db.default_pool();
    let cols = db::find_custom_columns_by_ids(pool, course.id, &col_ids).await?;
    if cols.len() != col_ids.len() {
        return Ok(not_found(&call));
    }

    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course_any(course.id, Some(login.user.id), &["view_all_grades", "manage_grades"])
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let vis = perms.visibility_filter(pool, course.id, login.user.id).await?;
    let allowed: HashSet<i64> = db::visible_student_user_ids(pool, course.id, true, true, &vis)
        .await?
        .into_iter()
        .collect();
    if user_ids.iter().any(|u| !allowed.contains(u)) {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(default_shard);
    let mut conn = canvas_db::shards::begin_write(pool).await?;
    let progress = db::create_progress(
        &mut conn,
        course.id,
        "Course",
        None,
        "custom_columns_submissions_update",
        now,
    )
    .await?;

    let data_arg = RubyValue::Array(
        parsed
            .into_iter()
            .map(|e| {
                // `params.permit(...).to_h[:column_data]` entries are indifferent hashes
                RubyValue::HashWithIndifferentAccess(vec![
                    (RubyValue::Str("user_id".into()), RubyValue::Str(e.user_id_raw)),
                    (RubyValue::Str("column_id".into()), RubyValue::Str(e.column_id_raw)),
                    (RubyValue::Str("content".into()), RubyValue::Str(e.content)),
                ])
            })
            .collect(),
    );
    let pm = ruby::PerformableMethod::new(
        ruby::Target::Class("CustomGradebookColumnDatum".into()),
        "process_bulk_update_custom_columns",
    )
    .args(vec![
        RubyValue::ActiveRecord {
            class: "Progress".into(),
            id: progress.id,
        },
        RubyValue::ActiveRecord {
            class: "Course".into(),
            id: course.id,
        },
        data_arg,
    ]);
    let job = RubyJob::ProgressWork {
        progress_id: progress.id,
        method: pm,
    };
    let opts = ruby::progress_job_options(shard_id);
    let enqueued = ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(job_id) = enqueued.id() {
        db::set_progress_delayed_job_id(&mut conn, progress.id, &job_id.to_string(), now).await?;
    }

    conn.commit().await?;
    Ok(call.json(progress_json(&progress, &call.origin)?))
}
