//! Gradebook data endpoints:
//! - `GET /courses/{course_id}/gradebook/user_ids` (846 reqs)
//! - `GET /courses/{course_id}/gradebook/grading_period_assignments` (145 reqs)
//! - `GET /courses/{course_id}/gradebook/final_grade_overrides` (96 reqs)
//! - `GET /courses/{course_id}/gradebook_upload/data` (28 reqs)
//! - `POST /courses/{course_id}/gradebook_csv` (6 reqs)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::gradebook_rows::{self as db, ScoreSortScope, UserIdsQuery};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perms, PrefSubKey, course_is_completed, get_gradebook_settings_map, global_id,
    load_course, not_found, unauthorized,
};
use crate::AppState;
use crate::api::{self, Call, Fallback};

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook/user_ids (846 reqs)
// ---------------------------------------------------------------------------

pub async fn user_ids(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let res = api::serve(app, req, move |call| handle_user_ids(call, course_id)).await;
    crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
}

fn json_str_val(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    }
}

async fn handle_user_ids(call: Call, raw_course_id: String) -> Outcome {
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

    let pool = call.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = global_id(shard, course.id);
    let now = call.ctx.clock.now_naive();

    let settings =
        get_gradebook_settings_map(pool, login.user.id, &PrefSubKey::Int(course_gid)).await?;

    let include_inactive = json_str_val(settings.get("show_inactive_enrollments")).as_deref() == Some("true");
    let include_concluded = json_str_val(settings.get("show_concluded_enrollments")).as_deref() == Some("true")
        || course_is_completed(&course, now);
    let column = json_str_val(settings.get("sort_rows_by_column_id"))
        .unwrap_or_else(|| "student".to_string());
    let sort_by = json_str_val(settings.get("sort_rows_by_setting_key"))
        .unwrap_or_else(|| "name".to_string());
    let direction = json_str_val(settings.get("sort_rows_by_direction"))
        .unwrap_or_else(|| "ascending".to_string());
    let descending = direction != "ascending";

    let filter_rows_by = settings.get("filter_rows_by").and_then(Value::as_object);
    let filter_cols_by = settings.get("filter_columns_by").and_then(Value::as_object);
    let selected_gp_id = filter_cols_by.and_then(|m| json_str_val(m.get("grading_period_id")));

    let multiselect = perms.site_admin_flag("multiselect_gradebook_filters").await?;
    let mut group_ids: Vec<i64> = Vec::new();
    if multiselect {
        if let Some(Value::Array(arr)) = filter_rows_by.and_then(|m| m.get("student_group_ids")) {
            let candidate_ids: Vec<i64> = arr
                .iter()
                .filter_map(|v| json_str_val(Some(v)).and_then(|s| s.parse::<i64>().ok()))
                .collect();
            if !candidate_ids.is_empty() && db::active_groups_exist(pool, &candidate_ids).await? {
                group_ids = candidate_ids;
            }
        }
    } else if let Some(gid_str) = filter_rows_by.and_then(|m| json_str_val(m.get("student_group_id")))
    {
        if gid_str != "0" && gid_str != "null" {
            if let Ok(gid) = gid_str.parse::<i64>() {
                if db::active_groups_exist(pool, &[gid]).await? {
                    group_ids.push(gid);
                }
            }
        }
    }

    let vis = perms.visibility_filter(pool, course.id, login.user.id).await?;
    let q = UserIdsQuery {
        course_id: course.id,
        include_inactive,
        include_concluded,
        vis: &vis,
        group_ids: &group_ids,
        descending,
    };

    let ids = if column == "student" {
        if sort_by == "name" || sort_by == "sortable_name" {
            db::gradebook_user_ids_by_sortable_name(pool, &q).await?
        } else {
            let pcol = match sort_by.as_str() {
                "login_id" => Some("unique_id"),
                "sis_user_id" => Some("sis_user_id"),
                "integration_id" => Some("integration_id"),
                _ => None,
            };
            if let Some(col) = pcol {
                let use_fixed = perms
                    .site_admin_flag("gradebook_use_sis_pseudonym_order_for_sorting")
                    .await?;
                db::gradebook_user_ids_by_pseudonym(pool, &q, col, use_fixed).await?
            } else {
                db::gradebook_user_ids_by_sortable_name(pool, &q).await?
            }
        }
    } else if column == "student_firstname" {
        db::gradebook_user_ids_by_first_name(pool, &q).await?
    } else if let Some(aid_str) = column
        .strip_prefix("assignment_group_")
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        let ag_id: i64 = aid_str.parse().unwrap_or(0);
        db::gradebook_user_ids_by_scores(pool, &q, ScoreSortScope::AssignmentGroup(ag_id)).await?
    } else if let Some(aid_str) = column
        .rsplit_once("assignment_")
        .map(|(_, r)| r)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        let aid: i64 = aid_str.parse().unwrap_or(0);
        match sort_by.as_str() {
            "grade" => db::gradebook_user_ids_by_assignment_grade(pool, &q, aid).await?,
            "missing" | "late" | "excused" | "unposted" => {
                let all_rows = db::gradebook_all_users_with_fake_flag(pool, &q).await?;
                let mut all_ids = Vec::new();
                let mut seen = HashSet::new();
                let mut fake_set = HashSet::new();
                for (uid, is_fake) in all_rows {
                    if is_fake {
                        fake_set.insert(uid);
                    }
                    if seen.insert(uid) {
                        all_ids.push(uid);
                    }
                }
                let index_map: HashMap<i64, usize> = all_ids
                    .iter()
                    .enumerate()
                    .map(|(i, &id)| (id, i))
                    .collect();
                let mut fake_ids: Vec<i64> = fake_set.iter().copied().collect();
                fake_ids.sort_by_key(|id| index_map.get(id).copied().unwrap_or(usize::MAX));
                let real_ids: Vec<i64> = all_ids
                    .iter()
                    .copied()
                    .filter(|id| !fake_set.contains(id))
                    .collect();
                let mut matched =
                    db::assignment_submission_status_user_ids(pool, aid, &real_ids, &sort_by, now)
                        .await?;
                matched.sort_by_key(|id| index_map.get(id).copied().unwrap_or(usize::MAX));
                let mut out = Vec::with_capacity(all_ids.len());
                let mut out_seen = HashSet::with_capacity(all_ids.len());
                for id in matched.into_iter().chain(real_ids).chain(fake_ids) {
                    if out_seen.insert(id) {
                        out.push(id);
                    }
                }
                out
            }
            _ => {
                // Rails returns nil when `sort_by` doesn't match any case branch
                return Ok(call.json(json!({ "user_ids": Value::Null })));
            }
        }
    } else if column == "total_grade" {
        let (_, periods) =
            db::course_grading_periods(pool, course.id, course.enrollment_term_id).await?;
        let gp_id: Option<i64> = if periods.is_empty() {
            None
        } else {
            match selected_gp_id.as_deref() {
                Some("0") => None,
                None | Some("null") => {
                    // `GradingPeriod.current_period_for(@course)`: period covering `now`
                    periods
                        .iter()
                        .find(|p| p.start_date <= now && now <= p.end_date)
                        .map(|p| p.id)
                }
                Some(s) => s.parse::<i64>().ok(),
            }
        };
        let scope = match gp_id {
            Some(gid) => ScoreSortScope::GradingPeriod(gid),
            None => ScoreSortScope::TotalGrade,
        };
        db::gradebook_user_ids_by_scores(pool, &q, scope).await?
    } else {
        db::gradebook_user_ids_by_sortable_name(pool, &q).await?
    };

    // Note: `gradebooks#user_ids` is NOT an API route (`canvas-string-ids` still applies if Accept header asks for it via `call.json`!)
    // In Rails, `render json: { user_ids: gradebook_user_ids.user_ids }` returns integer IDs (or stringified if `application/json+canvas-string-ids`!)
    // `GradebookUserIds#students` starts from `User.joins(...)`, which runs on
    // the request's shard: a course on another shard has no students there.
    let ids = if canvas_core::id::GlobalId(course.id).shard() != 0 { Vec::new() } else { ids };
    Ok(call.json(json!({ "user_ids": ids })))
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook/grading_period_assignments (145 reqs)
// ---------------------------------------------------------------------------

pub async fn grading_period_assignments(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let res = api::serve(app, req, move |call| {
        handle_grading_period_assignments(call, course_id)
    })
    .await;
    crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
}

async fn handle_grading_period_assignments(call: Call, raw_course_id: String) -> Outcome {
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

    let pool = call.ctx.app.db.default_pool();
    let (_, periods) =
        db::course_grading_periods(pool, course.id, course.enrollment_term_id).await?;
    if periods.is_empty() {
        return Ok(call.json(json!({ "grading_period_assignments": {} })));
    }

    let shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = global_id(shard, course.id);
    let settings =
        get_gradebook_settings_map(pool, login.user.id, &PrefSubKey::Int(course_gid)).await?;
    let show_concluded =
        json_str_val(settings.get("show_concluded_enrollments")).as_deref() == Some("true");
    let show_inactive =
        json_str_val(settings.get("show_inactive_enrollments")).as_deref() == Some("true");

    let rows =
        db::grading_period_assignments(pool, course.id, show_concluded, show_inactive).await?;
    let mut out = Map::new();
    for (gp_id, aids) in rows {
        let key = match gp_id {
            Some(id) => id.to_string(),
            None => "none".to_string(),
        };
        let vals: Vec<Value> = aids.into_iter().map(|id| Value::String(id.to_string())).collect();
        out.insert(key, Value::Array(vals));
    }
    Ok(call.json(json!({ "grading_period_assignments": Value::Object(out) })))
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook/final_grade_overrides (96 reqs)
// ---------------------------------------------------------------------------

pub async fn final_grade_overrides(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let res = api::serve(app, req, move |call| {
        handle_final_grade_overrides(call, course_id)
    })
    .await;
    crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
}

async fn handle_final_grade_overrides(call: Call, raw_course_id: String) -> Outcome {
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

    let pool = call.ctx.app.db.default_pool();
    let vis = perms.visibility_filter(pool, course.id, login.user.id).await?;
    let scores = db::final_grade_override_scores(pool, course.id, &vis).await?;

    let mut out: Map<String, Value> = Map::new();
    for s in scores {
        let user_key = s.user_id.to_string();
        let entry = out
            .entry(user_key)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .unwrap();
        let grade_info = json!({
            "percentage": s.override_score,
            "custom_grade_status_id": s.custom_grade_status_id,
        });
        if s.course_score {
            entry.insert("course_grade".into(), grade_info);
        } else if let Some(gp_id) = s.grading_period_id {
            let gp_map = entry
                .entry("grading_period_grades")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .unwrap();
            gp_map.insert(gp_id.to_string(), grade_info);
        }
    }

    Ok(call.json(json!({ "final_grade_overrides": Value::Object(out) })))
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook_upload/data (28 reqs)
// ---------------------------------------------------------------------------

pub async fn gradebook_upload_data(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_gradebook_upload_data(call, course_id)
    })
    .await
}

async fn handle_gradebook_upload_data(call: Call, raw_course_id: String) -> Outcome {
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let Some(ref login) = call.ctx.login else {
        return Ok(unauthorized(&call));
    };
    let mut perms = Perms::load(&call, &course).await?;
    if !perms
        .grants_course(course.id, Some(login.user.id), "manage_grades")
        .await?
    {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let Some(upload) = db::find_gradebook_upload(pool, course.id, login.user.id).await? else {
        return Ok(not_found(&call));
    };
    let raw_gradebook = upload.gradebook.as_deref().unwrap_or("");
    let parsed: Option<Value> = if raw_gradebook.is_empty() {
        Some(Value::Null)
    } else {
        serde_json::from_str(raw_gradebook).ok()
    };
    db::delete_gradebook_upload(pool, upload.id).await?;
    match parsed {
        Some(v) => Ok(call.json(v)),
        None => {
            use axum::response::IntoResponse;
            Ok((
                [(
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
                )],
                raw_gradebook.to_string(),
            )
                .into_response())
        }
    }
}

// ---------------------------------------------------------------------------
// POST /courses/{course_id}/gradebook_csv (6 reqs)
// ---------------------------------------------------------------------------

pub async fn gradebook_csv_create(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        handle_gradebook_csv_create(call, course_id)
    })
    .await
}

async fn handle_gradebook_csv_create(call: Call, raw_course_id: String) -> Outcome {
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
    gradebook_csv_enqueue(&call, &course, login.user.id, &mut perms).await
}

/// `Course#gradebook_to_csv_in_background`: the Progress, a hidden Attachment
/// and the GradebookCSV row, then `progress.process_job(course, :generate_csv)`.
/// `GradebookExporter` itself runs in that job (Ruby).
async fn gradebook_csv_enqueue(
    call: &Call,
    course: &db::CourseRow,
    me: i64,
    perms: &mut Perms<'_>,
) -> Outcome {
    use canvas_core::yaml::RubyValue;
    use canvas_jobs::ruby;
    let pool = call.ctx.app.db.default_pool();

    // the filename's `Time.zone.now`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    // The UI posts JSON: `current_view` is a boolean and `student_order` an
    // array of id strings; Rails passes them through as-is.
    fn param_to_ruby_any(p: &api::Param) -> RubyValue {
        match p {
            api::Param::Null => RubyValue::Nil,
            api::Param::Str(t) => RubyValue::Str(t.clone()),
            api::Param::Bool(b) => RubyValue::Bool(*b),
            api::Param::Num(n) => {
                if let Ok(i) = n.parse::<i64>() {
                    RubyValue::Int(i)
                } else if let Ok(f) = n.parse::<f64>() {
                    RubyValue::Float(f)
                } else {
                    RubyValue::Str(n.clone())
                }
            }
            api::Param::List(items) => {
                RubyValue::Array(items.iter().map(param_to_ruby_any).collect())
            }
            api::Param::Hash(map) => RubyValue::HashWithIndifferentAccess(
                map.iter()
                    .map(|(k, v)| (RubyValue::Str(k.clone()), param_to_ruby_any(v)))
                    .collect(),
            ),
        }
    }
    let text = |k: &str| -> RubyValue {
        match call.params.value(k) {
            None => RubyValue::Nil,
            Some(p) => param_to_ruby_any(p),
        }
    };
    let include_sis_id = perms.grants_course_any(course.id, Some(me), &["read_sis", "manage_sis"]).await?;
    let sym = |s: &str| RubyValue::Symbol(s.into());
    let mut options = vec![
        (sym("include_sis_id"), RubyValue::Bool(include_sis_id)),
        (sym("grading_period_id"), text("grading_period_id")),
        (sym("student_order"), text("student_order")),
        (sym("current_view"), text("current_view")),
    ];
    if let Some(order) = call.params.value("assignment_order") {
        let api::Param::List(items) = order else {
            return Err(Fallback::no_method_on("map", order));
        };
        let ids: Vec<RubyValue> = items
            .iter()
            .map(|p| match p {
                api::Param::Str(t) | api::Param::Num(t) => RubyValue::Int(api::paginate::ruby_to_i(t)),
                api::Param::Null => RubyValue::Int(0),
                other => {
                    // non-string/int item in `map(&:to_i)` raises NoMethodError in Rails
                    let _ = other;
                    RubyValue::Nil
                }
            })
            .collect();
        if ids.iter().any(|v| matches!(v, RubyValue::Nil)) {
            return Err(Fallback::raised("NoMethodError", "undefined method 'to_i'".into()));
        }
        options.push((sym("assignment_order"), RubyValue::Array(ids)));
    }
    // `allow_gradebook_show_first_last_names? && gradebook_show_first_last_names && params[...]`
    match call.params.value("show_student_first_last_name") {
        None | Some(api::Param::Null | api::Param::Bool(false)) => {}
        Some(p) => {
            let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
            let allowed = crate::page::env_helpers::account_inherited_bool(&chain, "allow_gradebook_show_first_last_names", false)
                && perms.site_admin_flag("gradebook_show_first_last_names").await?;
            if allowed {
                let v = match p {
                    api::Param::Bool(b) => *b,
                    api::Param::Str(t) | api::Param::Num(t) => {
                        matches!(t.trim().to_ascii_lowercase().as_str(), "1" | "t" | "true" | "yes" | "on")
                    }
                    _ => false,
                };
                options.push((sym("show_student_first_last_name"), RubyValue::Bool(v)));
            }
        }
    }

    let now = call.ctx.clock.now_naive();
    let short_name = course.course_code.clone().unwrap_or_default();
    let filename = format!("{}_Grades-{short_name}.csv", zone.utc_to_local(now).format("%FT%H%M")).replace(['/', ' '], "_");
    let root = call.ctx.domain_root_account.id;
    let shard = canvas_db::default_shard_id(pool).await?;

    let mut tx = canvas_db::shards::begin_write(pool).await?;
    let progress = canvas_jobs::progress::create(&mut tx, "gradebook_to_csv", "Course", course.id, Some(me), now).await?;
    tx.commit().await?;
    let folder = canvas_db::files_store::get_or_create_unfiled_folder(pool, "User", me, root, now).await?;
    let uuid = crate::file_store::generate_uuid();
    let ns = format!("account_{root}");
    let att = canvas_db::files_store::insert_attachment(
        pool,
        &canvas_db::files_store::NewAttachment {
            context_type: "User",
            context_id: me,
            root_account_id: root,
            folder_id: Some(folder.id),
            user_id: None,
            filename: &filename,
            display_name: &filename,
            content_type: "text/csv",
            uuid: &uuid,
            locked: false,
            file_state: "hidden",
            workflow_state: "pending_upload",
            category: "uncategorized",
            namespace: Some(&ns),
            size: None,
            md5: None,
            now,
        },
    )
    .await?;
    let mut tx = canvas_db::shards::begin_write(pool).await?;
    db::upsert_gradebook_csv(&mut tx, course.id, me, att.id, progress.id).await?;
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.priority = canvas_jobs::queue::priority::HIGH;
    ruby::progress_process_job(
        &mut tx,
        &progress,
        ruby::Target::ActiveRecord { class: "Course".into(), id: course.id },
        "generate_csv",
        vec![
            RubyValue::ActiveRecord { class: "User".into(), id: me },
            RubyValue::Hash(options),
            RubyValue::ActiveRecord { class: "Attachment".into(), id: att.id },
        ],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(call.json(json!({ "attachment_id": att.id, "progress_id": progress.id, "filename": filename })))
}
