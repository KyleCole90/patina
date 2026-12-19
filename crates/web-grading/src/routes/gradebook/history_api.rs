//! `GradebookHistoryApiController`:
//! - `GET /api/v1/courses/{course_id}/gradebook_history/days`
//! - `GET /api/v1/courses/{course_id}/gradebook_history/{date}`
//! - `GET /api/v1/courses/{course_id}/gradebook_history/{date}/graders/{grader_id}/assignments/{assignment_id}/submissions`
//! - `GET /api/v1/courses/{course_id}/gradebook_history/feed`

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::gradebook_rows as db;
use canvas_db::submissions_rows::parse_submission_version_yaml;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submission::SubmissionArgs;
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, full_submission_attempt_json,
};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perms, load_course, not_found, parse_id, str_to_bool, strip_json_ext,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::courses::view;
use crate::routes::submissions::{SubPerm, sub_encryption_key, sub_jwt_key};

const DEFAULT_GRADER_NAME: &str = "Graded on submission";


/// Every refusal here is the `require_manage_grades` before_action's.
fn unauthorized(call: &Call) -> axum::response::Response {
    crate::session_sync::Filters::Halted.mark(super::unauthorized(call))
}

pub async fn days(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_days(call, course_id)).await
}

pub async fn day_details(
    State(app): State<AppState>,
    Path((course_id, date)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_day_details(call, course_id, date)
    })
    .await
}

pub async fn submissions(
    State(app): State<AppState>,
    Path((course_id, date, grader_id, assignment_id)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        handle_submissions(call, course_id, date, grader_id, assignment_id)
    })
    .await
}

pub async fn feed(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| handle_feed(call, course_id)).await
}

fn parse_day_bounds(
    raw_date: &str,
    tz: &crate::routes::calendar::tz::CalTz,
) -> Result<(NaiveDateTime, NaiveDateTime), Fallback> {
    let clean = strip_json_ext(raw_date);
    let d = NaiveDate::parse_from_str(clean, "%Y-%m-%d")
        .map_err(|_| Fallback::raised("Date::Error", "invalid date".into()))?;
    let start_local = d.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
    let end_local = d.and_time(NaiveTime::from_hms_nano_opt(23, 59, 59, 999_999_999).unwrap());
    Ok((tz.local_to_utc(start_local), tz.local_to_utc(end_local)))
}

async fn resolve_history_tz(
    call: &Call,
    user_id: i64,
    course: &db::CourseRow,
) -> Result<crate::routes::calendar::tz::CalTz, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (user_tz, root_tz) =
        db::user_and_root_time_zones(pool, user_id, course.root_account_id).await?;
    let primary = user_tz
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| course.time_zone.as_deref().filter(|s| !s.trim().is_empty()));
    crate::routes::calendar::tz::CalTz::for_request(primary, root_tz.as_deref())
}

async fn serialize_assignments_map(
    call: &Call,
    course_id: i64,
    viewer: i64,
    assignment_ids: &[i64],
) -> Result<HashMap<i64, Value>, Fallback> {
    if assignment_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: assignment_ids.to_vec(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, None).await?;
    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;
    let out = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let mut map = HashMap::with_capacity(assignment_ids.len());
            for &aid in assignment_ids {
                let args = AssignmentArgs {
                    assignment: aid,
                    ..AssignmentArgs::default()
                };
                let j = av.assignment_json(&args)?;
                map.insert(aid, Value::Object(j));
            }
            Ok::<_, canvas_serializers::ProjectionError>(map)
        })
        .await??;
    Ok(out)
}

async fn handle_days(call: Call, raw_course_id: String) -> Outcome {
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
    let tz = resolve_history_tz(&call, login.user.id, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let all_subs = db::history_submissions(pool, course.id, None, None, None).await?;
    let Some(page) = Page::from_params(&call.params, all_subs.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let shown = rails_page_order(pool, &page, course.id, None, &all_subs).await?;
    let shown = shown.as_slice();
    let base = format!(
        "{}/api/v1/courses/{}/gradebook_history/days",
        call.origin, canvas_core::id::GlobalId(course.id).to_param()
    );
    if shown.is_empty() {
        return Ok(api::with_link(
            call.json(Value::Array(vec![])),
            &page.link_header(&base, &call.params),
        ));
    }

    let mut unique_aids: Vec<i64> = Vec::new();
    let mut seen_aids: HashSet<i64> = HashSet::new();
    for s in shown {
        if seen_aids.insert(s.assignment_id) {
            unique_aids.push(s.assignment_id);
        }
    }
    let asg_map = serialize_assignments_map(&call, course.id, login.user.id, &unique_aids).await?;

    // day -> grader_id -> (grader_name, IndexMap<assignment_id, Value>)
    let mut days_map: IndexMap<String, IndexMap<i64, (String, IndexMap<i64, Value>)>> =
        IndexMap::new();
    for s in shown {
        let day_str = s
            .graded_at
            .map(|dt| tz.utc_to_local(dt).date().format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let (gid, gname) = match (s.grader_id.filter(|&id| id > 0), s.grader_name.as_deref()) {
            (Some(id), Some(name)) => (id, name.to_string()),
            _ => (0, DEFAULT_GRADER_NAME.to_string()),
        };
        let graders = days_map.entry(day_str).or_default();
        let entry = graders
            .entry(gid)
            .or_insert_with(|| (gname, IndexMap::new()));
        if !entry.1.contains_key(&s.assignment_id) {
            if let Some(aj) = asg_map.get(&s.assignment_id) {
                entry.1.insert(s.assignment_id, aj.clone());
            }
        }
    }

    let mut rows: Vec<(String, Value)> = days_map
        .into_iter()
        .map(|(date, graders)| {
            let graders_arr: Vec<Value> = graders
                .into_iter()
                .map(|(id, (name, asgs))| {
                    let mut gm = Map::new();
                    gm.insert("name".into(), Value::String(name));
                    gm.insert("id".into(), json!(id));
                    gm.insert("assignments".into(), Value::Array(asgs.into_values().collect()));
                    Value::Object(gm)
                })
                .collect();
            let mut dm = Map::new();
            dm.insert("graders".into(), Value::Array(graders_arr));
            dm.insert("date".into(), Value::String(date.clone()));
            (date, Value::Object(dm))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let body: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();

    Ok(api::with_link(
        call.json(Value::Array(body)),
        &page.link_header(&base, &call.params),
    ))
}

async fn handle_day_details(call: Call, raw_course_id: String, raw_date: String) -> Outcome {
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
    let tz = resolve_history_tz(&call, login.user.id, &course).await?;

    let bounds = parse_day_bounds(&raw_date, &tz)?;
    let pool = call.ctx.app.db.default_pool();
    let all_subs = db::history_submissions(pool, course.id, Some(bounds), None, None).await?;
    let Some(page) = Page::from_params(&call.params, all_subs.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let shown = rails_page_order(pool, &page, course.id, Some(bounds), &all_subs).await?;
    let shown = shown.as_slice();
    let clean_date = strip_json_ext(&raw_date);
    let base = format!(
        "{}/api/v1/courses/{}/gradebook_history/{clean_date}",
        call.origin, canvas_core::id::GlobalId(course.id).to_param()
    );
    if shown.is_empty() {
        return Ok(api::with_link(
            call.json(Value::Array(vec![])),
            &page.link_header(&base, &call.params),
        ));
    }

    let mut unique_aids: Vec<i64> = Vec::new();
    let mut seen_aids: HashSet<i64> = HashSet::new();
    for s in shown {
        if seen_aids.insert(s.assignment_id) {
            unique_aids.push(s.assignment_id);
        }
    }
    let asg_map = serialize_assignments_map(&call, course.id, login.user.id, &unique_aids).await?;

    let mut graders: IndexMap<i64, (String, IndexMap<i64, Value>)> = IndexMap::new();
    for s in shown {
        let (gid, gname) = match (s.grader_id.filter(|&id| id > 0), s.grader_name.as_deref()) {
            (Some(id), Some(name)) => (id, name.to_string()),
            _ => (0, DEFAULT_GRADER_NAME.to_string()),
        };
        let entry = graders
            .entry(gid)
            .or_insert_with(|| (gname, IndexMap::new()));
        if !entry.1.contains_key(&s.assignment_id) {
            if let Some(aj) = asg_map.get(&s.assignment_id) {
                entry.1.insert(s.assignment_id, aj.clone());
            }
        }
    }
    let body: Vec<Value> = graders
        .into_iter()
        .map(|(id, (name, asgs))| {
            let mut gm = Map::new();
            gm.insert("name".into(), Value::String(name));
            gm.insert("id".into(), json!(id));
            gm.insert("assignments".into(), Value::Array(asgs.into_values().collect()));
            Value::Object(gm)
        })
        .collect();

    Ok(api::with_link(
        call.json(Value::Array(body)),
        &page.link_header(&base, &call.params),
    ))
}

async fn render_versions_json(
    call: &Call,
    course_id: i64,
    viewer: i64,
    version_rows: &[db::SubmissionVersionRow],
    sub_ids: &[i64],
    asg_ids: &[i64],
    extra_user_ids: &[i64],
) -> Result<Vec<Map<String, Value>>, Fallback> {
    if version_rows.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: asg_ids.to_vec(),
        submissions: sub_ids.to_vec(),
        users: extra_user_ids.to_vec(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let extras = SubmissionExtrasRows::load(
        pool,
        &SubmissionExtrasNeed {
            viewer: Some(viewer),
            ..SubmissionExtrasNeed::default()
        },
        &rows.submissions,
        domain_root,
    )
    .await?;

    // Parse all version YAML snapshots up front so we know every grader_id we need names for.
    let mut parsed_versions: Vec<(i64, Option<i32>, canvas_db::serializer_assignment_rows::Submission)> =
        Vec::with_capacity(version_rows.len());
    let mut user_ids_to_name: HashSet<i64> = HashSet::new();
    for v in version_rows {
        let Some(base_sub) = rows.submissions.get(&v.versionable_id) else {
            continue;
        };
        let raw_yaml = v.yaml.as_deref().unwrap_or("");
        let mut ver_sub = if raw_yaml.trim().is_empty() {
            base_sub.clone()
        } else {
            let _ = crate::api::raised::yaml(raw_yaml)?;
            parse_submission_version_yaml(base_sub, raw_yaml).unwrap_or_else(|_| base_sub.clone())
        };
        ver_sub.id = base_sub.id;
        // Match `Submission#submitted_at`: returns nil when `submission_type` is nil.
        if ver_sub.submission_type.is_none() {
            ver_sub.submitted_at = None;
        }
        user_ids_to_name.insert(base_sub.user_id);
        if let Some(gid) = base_sub.grader_id.filter(|&id| id > 0) {
            user_ids_to_name.insert(gid);
        }
        if let Some(gid) = ver_sub.grader_id.filter(|&id| id > 0) {
            user_ids_to_name.insert(gid);
        }
        parsed_versions.push((base_sub.id, v.number, ver_sub));
    }

    let uid_vec: Vec<i64> = user_ids_to_name.into_iter().collect();
    let user_names: HashMap<i64, String> = db::user_names_by_ids(pool, &uid_vec)
        .await?
        .into_iter()
        .collect();

    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;
    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;

    let out = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let mut results = Vec::with_capacity(parsed_versions.len());
            for (sub_id, ver_num, ver_sub) in &parsed_versions {
                let current_sub = &rows.submissions[sub_id];
                let asg = &rows.assignments[&current_sub.assignment_id];
                let s_args = SubmissionArgs {
                    submission: *sub_id,
                    assignment: asg.id,
                    includes: &[],
                    response_fields: None,
                    exclude_response_fields: &[],
                    anonymize_user_id: false,
                };
                let mut hash = full_submission_attempt_json(
                    &av,
                    &extras,
                    ver_sub,
                    asg,
                    &s_args,
                    false,
                    *ver_num,
                )?;
                let ver_grader_name = hash
                    .get("grader_id")
                    .and_then(Value::as_i64)
                    .filter(|&id| id > 0)
                    .and_then(|id| user_names.get(&id).cloned())
                    .unwrap_or_else(|| DEFAULT_GRADER_NAME.to_string());
                let cur_grader_name = current_sub
                    .grader_id
                    .filter(|&id| id > 0)
                    .and_then(|id| user_names.get(&id).cloned())
                    .unwrap_or_else(|| DEFAULT_GRADER_NAME.to_string());
                let student_name = user_names
                    .get(&current_sub.user_id)
                    .cloned()
                    .unwrap_or_default();

                hash.insert("grader".into(), Value::String(ver_grader_name));
                hash.insert(
                    "assignment_name".into(),
                    asg.title.clone().map_or(Value::Null, Value::String),
                );
                hash.insert("user_name".into(), Value::String(student_name));
                hash.insert(
                    "current_grade".into(),
                    current_sub.grade.clone().map_or(Value::Null, Value::String),
                );
                hash.insert(
                    "current_graded_at".into(),
                    current_sub
                        .graded_at
                        .map_or(Value::Null, |dt| Value::String(api::json::time(dt.and_utc()))),
                );
                hash.insert("current_grader".into(), Value::String(cur_grader_name));
                results.push(hash);
            }
            Ok::<_, canvas_serializers::ProjectionError>(results)
        })
        .await??;

    Ok(out)
}

async fn handle_submissions(
    call: Call,
    raw_course_id: String,
    raw_date: String,
    raw_grader_id: String,
    raw_assignment_id: String,
) -> Outcome {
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
    let tz = resolve_history_tz(&call, login.user.id, &course).await?;

    let bounds = parse_day_bounds(&raw_date, &tz)?;
    let grader_id = crate::api::paginate::ruby_to_i(strip_json_ext(&raw_grader_id));
    let Some(aid) = parse_id(&raw_assignment_id) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    if !db::assignment_exists(pool, aid).await? {
        return Ok(not_found(&call));
    }

    let all_subs = db::history_submissions(
        pool,
        course.id,
        Some(bounds),
        Some(grader_id),
        Some(aid),
    )
    .await?;
    let Some(page) = Page::from_params(&call.params, all_subs.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let shown = page.slice(&all_subs);
    let clean_date = strip_json_ext(&raw_date);
    let clean_grader = strip_json_ext(&raw_grader_id);
    let base = format!(
        "{}/api/v1/courses/{}/gradebook_history/{clean_date}/graders/{clean_grader}/assignments/{aid}/submissions",
        call.origin, canvas_core::id::GlobalId(course.id).to_param()
    );
    if shown.is_empty() {
        return Ok(api::with_link(
            call.json(Value::Array(vec![])),
            &page.link_header(&base, &call.params),
        ));
    }

    let sub_ids: Vec<i64> = shown.iter().map(|s| s.id).collect();
    let user_ids: Vec<i64> = shown.iter().map(|s| s.user_id).collect();
    let version_rows = db::versions_for_submissions(pool, &sub_ids).await?;
    let versions_json = render_versions_json(
        &call,
        course.id,
        login.user.id,
        &version_rows,
        &sub_ids,
        &[aid],
        &user_ids,
    )
    .await?;

    let mut grouped: IndexMap<i64, Vec<Map<String, Value>>> = IndexMap::new();
    for vj in versions_json {
        if let Some(sid) = vj.get("id").and_then(Value::as_i64) {
            grouped.entry(sid).or_default().push(vj);
        }
    }

    let mut out: Vec<Value> = Vec::with_capacity(grouped.len());
    for (submission_id, sub_versions) in grouped {
        let mut prior_id: Option<Value> = None;
        let mut prior_grade: Value = Value::Null;
        let mut prior_score: Value = Value::Null;
        let mut prior_graded_at: Value = Value::Null;
        let mut prior_grader: Value = Value::Null;

        let mut filtered: Vec<Value> = Vec::new();
        for mut ver in sub_versions {
            let cur_score = ver.get("score").cloned().unwrap_or(Value::Null);
            let cur_grade = ver.get("grade").cloned().unwrap_or(Value::Null);
            let cur_graded_at = ver.get("graded_at").cloned().unwrap_or(Value::Null);
            let cur_grader = ver.get("grader").cloned().unwrap_or(Value::Null);
            let cur_id = ver.get("id").cloned();

            if !cur_score.is_null() && (prior_id.is_none() || prior_score != cur_score) {
                if prior_id.is_none() || prior_graded_at.is_null() || cur_graded_at.is_null() {
                    ver.insert("previous_grade".into(), Value::Null);
                    ver.insert("previous_graded_at".into(), Value::Null);
                    ver.insert("previous_grader".into(), Value::Null);
                } else if prior_score != cur_score {
                    ver.insert("previous_grade".into(), prior_grade.clone());
                    ver.insert("previous_graded_at".into(), prior_graded_at.clone());
                    ver.insert("previous_grader".into(), prior_grader.clone());
                }
                ver.insert("new_grade".into(), cur_grade.clone());
                ver.insert("new_graded_at".into(), cur_graded_at.clone());
                ver.insert("new_grader".into(), cur_grader.clone());
                ver.insert("new_score".into(), cur_score.clone());
                filtered.push(Value::Object(ver));
            }
            prior_id = cur_id;
            prior_grade = cur_grade;
            prior_score = cur_score;
            prior_graded_at = cur_graded_at;
            prior_grader = cur_grader;
        }
        filtered.reverse();
        out.push(json!({
            "submission_id": submission_id,
            "versions": filtered,
        }));
    }

    Ok(api::with_link(
        call.json(Value::Array(out)),
        &page.link_header(&base, &call.params),
    ))
}

fn feed_link_header(
    page: &Page,
    base: &str,
    course_id: i64,
    params: &crate::api::Params,
) -> String {
    let mut extras: Vec<(&str, String)> = Vec::new();
    if let Some(v) = params.get("ascending") {
        extras.push(("ascending", v.to_string()));
    }
    if let Some(v) = params.get("assignment_id") {
        extras.push(("assignment_id", v.to_string()));
    }
    extras.push(("course_id", course_id.to_string()));
    // `ApiRouteSet#route` defaults `format` to json, with or without `.json`
    extras.push(("format", "json".to_string()));
    if let Some(v) = params.get("user_id") {
        extras.push(("user_id", v.to_string()));
    }
    let last_page: i128 = if page.total == 0 {
        1
    } else {
        ((page.total + page.per_page - 1) / page.per_page) as i128
    };
    // `api_v1_gradebook_history_feed_url(@context, params.permit(...))`, then
    // `Api.build_links_hash` appends the request's own query (repeating
    // `assignment_id`) ahead of `page` and `per_page`
    let path = format!(
        "{base}?{}",
        extras.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
    );
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let url = |p: i128| {
        if query.is_empty() {
            format!("{path}&page={p}&per_page={}", page.per_page)
        } else {
            format!("{path}&{query}&page={p}&per_page={}", page.per_page)
        }
    };
    let mut links = Vec::new();
    links.push(format!("<{}>; rel=\"current\"", url(page.current)));
    if page.current < last_page {
        links.push(format!("<{}>; rel=\"next\"", url(page.current + 1)));
    }
    if page.current > 1 {
        links.push(format!("<{}>; rel=\"prev\"", url(page.current - 1)));
    }
    links.push(format!("<{}>; rel=\"first\"", url(1)));
    links.push(format!("<{}>; rel=\"last\"", url(last_page)));
    links.join(",")
}

async fn handle_feed(call: Call, raw_course_id: String) -> Outcome {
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
    let user_filter = match call.params.get("user_id") {
        Some(raw) => {
            let Some(uid) = parse_id(raw) else {
                return Ok(not_found(&call));
            };
            if !db::user_exists(pool, uid).await? {
                return Ok(not_found(&call));
            }
            Some(uid)
        }
        None => None,
    };
    let assignment_filter = match call.params.get("assignment_id") {
        Some(raw) => {
            let Some(aid) = parse_id(raw) else {
                return Ok(not_found(&call));
            };
            if !db::assignment_exists(pool, aid).await? {
                return Ok(not_found(&call));
            }
            Some(aid)
        }
        None => None,
    };
    let ascending = str_to_bool(call.params.get("ascending"));
    let version_ids =
        db::feed_version_ids(pool, course.id, assignment_filter, user_filter, ascending).await?;
    let Some(page) = Page::from_params(&call.params, version_ids.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let shown_ids = page.slice(&version_ids);
    let base = format!(
        "{}/api/v1/courses/{}/gradebook_history/feed",
        call.origin, canvas_core::id::GlobalId(course.id).to_param()
    );
    let link = feed_link_header(&page, &base, course.id, &call.params);
    if shown_ids.is_empty() {
        return Ok(api::with_link(call.json(Value::Array(vec![])), &link));
    }

    let raw_versions = db::versions_by_ids(pool, shown_ids).await?;
    let by_vid: HashMap<i64, db::SubmissionVersionRow> = raw_versions
        .into_iter()
        .map(|v| (v.version_id, v))
        .collect();
    let ordered_versions: Vec<db::SubmissionVersionRow> = shown_ids
        .iter()
        .filter_map(|vid| by_vid.get(vid).cloned())
        .collect();

    let mut sub_ids_set: HashSet<i64> = HashSet::new();
    let mut sub_ids: Vec<i64> = Vec::new();
    for v in &ordered_versions {
        if sub_ids_set.insert(v.versionable_id) {
            sub_ids.push(v.versionable_id);
        }
    }
    let sub_meta = db::submission_meta_by_ids(pool, &sub_ids).await?;
    let mut asg_ids: Vec<i64> = Vec::new();
    let mut seen_asgs: HashSet<i64> = HashSet::new();
    let mut user_ids: Vec<i64> = Vec::new();
    let mut seen_users: HashSet<i64> = HashSet::new();
    for &(_, aid, uid, gid) in &sub_meta {
        if seen_asgs.insert(aid) {
            asg_ids.push(aid);
        }
        if seen_users.insert(uid) {
            user_ids.push(uid);
        }
        if let Some(g) = gid.filter(|&id| id > 0) {
            if seen_users.insert(g) {
                user_ids.push(g);
            }
        }
    }

    let versions_json = render_versions_json(
        &call,
        course.id,
        login.user.id,
        &ordered_versions,
        &sub_ids,
        &asg_ids,
        &user_ids,
    )
    .await?;
    let body: Vec<Value> = versions_json.into_iter().map(Value::Object).collect();

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// The page of `all_subs` in the order Rails' paginated query returns it.
async fn rails_page_order(
    pool: &canvas_db::PgPool,
    page: &Page,
    course_id: i64,
    bounds: Option<(NaiveDateTime, NaiveDateTime)>,
    all_subs: &[db::HistorySubmissionRow],
) -> Result<Vec<db::HistorySubmissionRow>, Fallback> {
    let offset = page.range().start as i64;
    let ids = db::history_page_ids(pool, course_id, bounds, page.per_page, offset).await?;
    let ordered: Vec<_> = ids.iter().filter_map(|id| all_subs.iter().find(|s| s.id == *id).cloned()).collect();
    if ordered.len() == page.slice(all_subs).len() {
        return Ok(ordered);
    }
    // the page sets differ (Rails counts deleted submissions): keep ours
    Ok(page.slice(all_subs).to_vec())
}
