//! Planner API: `planner#index`, `planner_notes#{index,show,create,update,destroy}`,
//! and `planner_overrides#{index,show,create,update,destroy}`.

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::dashboard_rows::{self as db, PlannerNoteRow, PlannerOverrideRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::{Duration, NaiveTime};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, check_limited_access_for_students, decode_prefs_hash, fmt_time, opt_time,
    parse_local_id, parse_planner_date, parse_user_param, read_all_nicknames, require_user,
    ruby_array, unauthorized, value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

fn plannable_type_to_class(api_type: &str) -> Option<&'static str> {
    match api_type {
        "discussion_topic" => Some("DiscussionTopic"),
        "announcement" => Some("Announcement"),
        "quiz" => Some("Quizzes::Quiz"),
        "assignment" => Some("Assignment"),
        "wiki_page" => Some("WikiPage"),
        "planner_note" => Some("PlannerNote"),
        "calendar_event" => Some("CalendarEvent"),
        "assessment_request" => Some("AssessmentRequest"),
        "sub_assignment" => Some("SubAssignment"),
        "peer_review_sub_assignment" => Some("PeerReviewSubAssignment"),
        _ => None,
    }
}

fn class_to_plannable_type(class_name: &str) -> Option<&'static str> {
    match class_name {
        "DiscussionTopic" => Some("discussion_topic"),
        "Announcement" => Some("announcement"),
        "Quizzes::Quiz" => Some("quiz"),
        "Assignment" => Some("assignment"),
        "WikiPage" => Some("wiki_page"),
        "PlannerNote" => Some("planner_note"),
        "CalendarEvent" => Some("calendar_event"),
        "AssessmentRequest" => Some("assessment_request"),
        "SubAssignment" => Some("sub_assignment"),
        "PeerReviewSubAssignment" => Some("peer_review_sub_assignment"),
        _ => None,
    }
}

fn linked_object_api_type(class_name: &str) -> Option<(&'static str, &'static str)> {
    match class_name {
        "Announcement" => Some(("announcement", "announcement")),
        "Assignment" => Some(("assignment", "assignment")),
        "DiscussionTopic" => Some(("discussion_topic", "discussion_topic")),
        "WikiPage" => Some(("wiki_page", "wiki_page")),
        "Quizzes::Quiz" => Some(("quiz", "quiz")),
        _ => None,
    }
}

fn planner_note_json(note: &PlannerNoteRow, origin: &str) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(note.id));
    m.insert("todo_date".into(), opt_time(note.todo_date));
    m.insert("title".into(), json!(note.title));
    m.insert("details".into(), json!(note.details));
    m.insert("user_id".into(), json!(note.user_id));
    m.insert("course_id".into(), json!(note.course_id));
    m.insert("workflow_state".into(), json!(note.workflow_state));
    m.insert("created_at".into(), json!(fmt_time(note.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(note.updated_at)));
    if let (Some(ltype), Some(lid)) = (note.linked_object_type.as_deref(), note.linked_object_id) {
        let Some((api_type, _)) = linked_object_api_type(ltype) else {
            return Err(Fallback("unknown planner_note linked_object_type"));
        };
        let Some(cid) = note.course_id else {
            return Err(Fallback("linked planner_note without course_id"));
        };
        let (api_url, html_url) = match ltype {
            "Assignment" => (
                format!("{origin}/api/v1/courses/{cid}/assignments/{lid}"),
                format!("{origin}/courses/{cid}/assignments/{lid}"),
            ),
            "DiscussionTopic" | "Announcement" => (
                format!("{origin}/api/v1/courses/{cid}/discussion_topics/{lid}"),
                format!("{origin}/courses/{cid}/discussion_topics/{lid}"),
            ),
            "WikiPage" => (
                format!("{origin}/api/v1/courses/{cid}/pages/page_id:{lid}"),
                format!("{origin}/courses/{cid}/pages/page_id:{lid}"),
            ),
            "Quizzes::Quiz" => (
                format!("{origin}/api/v1/courses/{cid}/quizzes/{lid}"),
                format!("{origin}/courses/{cid}/quizzes/{lid}"),
            ),
            _ => return Err(Fallback("unknown linked_object_type")),
        };
        m.insert("linked_object_id".into(), json!(lid));
        m.insert("linked_object_type".into(), json!(api_type));
        m.insert("linked_object_url".into(), json!(api_url));
        m.insert("linked_object_html_url".into(), json!(html_url));
    }
    Ok(Value::Object(m))
}

fn planner_override_json(
    ov: &PlannerOverrideRow,
    type_override: Option<&str>,
    associated_assignment_id: Option<i64>,
) -> Value {
    let eff_type = type_override.unwrap_or(&ov.plannable_type);
    let api_type = class_to_plannable_type(eff_type);
    let mut m = Map::new();
    m.insert("id".into(), json!(ov.id));
    m.insert("plannable_type".into(), json!(api_type));
    m.insert("plannable_id".into(), json!(ov.plannable_id));
    m.insert("user_id".into(), json!(ov.user_id));
    m.insert("workflow_state".into(), json!(ov.workflow_state));
    m.insert("marked_complete".into(), json!(ov.marked_complete));
    m.insert("deleted_at".into(), opt_time(ov.deleted_at));
    m.insert("created_at".into(), json!(fmt_time(ov.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(ov.updated_at)));
    m.insert("dismissed".into(), json!(ov.dismissed));
    m.insert("assignment_id".into(), json!(associated_assignment_id));
    Value::Object(m)
}

async fn ensure_utc_timezone(call: &Call, user_id: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user = db::user_prefs(pool, user_id).await?.ok_or(Fallback("user row"))?;
    if user.time_zone.as_deref().is_some_and(|z| z != "UTC" && z != "Etc/UTC") {
        return Err(Fallback("non-UTC user time zone"));
    }
    let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    if root.default_time_zone.as_deref().is_some_and(|z| z != "UTC" && z != "Etc/UTC") {
        return Err(Fallback("non-UTC root time zone"));
    }
    Ok(())
}

// ============================================================================
// GET /api/v1/planner/items & /api/v1/users/:user_id/planner/items
// ============================================================================

pub async fn items_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, |call| planner_items_action(call, None)).await
}

pub async fn user_items_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| planner_items_action(call, Some(user_id))).await
}

async fn planner_items_action(call: Call, path_user_id: Option<String>) -> Outcome {
    let filter = call.params.get("filter").map(str::to_string);
    if filter.as_deref() == Some("all_ungraded_todo_items") {
        return Err(Fallback("planner all_ungraded_todo_items"));
    }
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    if call.params.get("page").is_some_and(|p| p != "first" && p != "1") {
        return Err(Fallback("planner bookmark pagination page"));
    }
    ensure_utc_timezone(&call, me).await?;

    let pool = call.ctx.app.db.default_pool();
    let includes = ruby_array(&call.params, "include");
    let include_concluded = includes.iter().any(|s| s == "concluded");
    let include_all_courses = includes.iter().any(|s| s == "all_courses");
    let mut raw_context_codes = ruby_array(&call.params, "context_codes");
    let has_context_codes = !raw_context_codes.is_empty();

    // set_user (app/controllers/planner_controller.rb:180-203)
    // Narrow context_codes to courses where caller actively observes observed_user_id
    // before any filter path runs (unless include[]=all_courses).
    let target_user = if let Some(ref uid_str) = path_user_id {
        let uid = parse_user_param(uid_str, me)?;
        if uid != me {
            return Err(Fallback("planner items for another user_id"));
        }
        uid
    } else if let Some(obs_str) = call.params.get("observed_user_id") {
        if !has_context_codes && !include_all_courses {
            return Ok(unauthorized(&call));
        }
        let obs_id = parse_local_id(obs_str)?;
        if db::user_prefs(pool, obs_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        if !include_all_courses {
            let valid_course_ids: HashSet<i64> = db::observer_course_ids(pool, me, obs_id)
                .await?
                .into_iter()
                .collect();
            let mut narrowed = Vec::with_capacity(raw_context_codes.len());
            for code in raw_context_codes {
                if let Some(rest) = code.strip_prefix("course_") {
                    if let Some(gid) = canvas_core::id::GlobalId::parse(rest) {
                        if gid.shard() != 0 {
                            return Err(Fallback("cross-shard id"));
                        }
                        if valid_course_ids.contains(&gid.0) {
                            narrowed.push(code);
                        }
                    }
                }
            }
            raw_context_codes = narrowed;
            if raw_context_codes.is_empty() {
                return Ok(unauthorized(&call));
            }
        }
        obs_id
    } else {
        me
    };

    // set_date_range
    let now = call.ctx.clock.now_naive();
    let today_start = now.date().and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
    let raw_start = call.params.get("start_date").filter(|s| !s.trim().is_empty());
    let raw_end = call.params.get("end_date").filter(|s| !s.trim().is_empty());
    let (start_date, end_date) = if raw_start.is_none() && raw_end.is_none() {
        (today_start - Duration::days(14), today_start + Duration::days(14))
    } else {
        let s = match parse_planner_date("start_date", raw_start, Some(today_start - Duration::days(3652)), false) {
            Ok(Some(dt)) => dt,
            Ok(None) => today_start - Duration::days(3652),
            Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
        };
        let e = match parse_planner_date("end_date", raw_end, Some(today_start + Duration::days(3652)), false) {
            Ok(Some(dt)) => dt,
            Ok(None) => today_start + Duration::days(3652),
            Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
        };
        (s, e)
    };

    // Account calendars check: if any visible account calendar exists, fallback.
    if db::any_visible_account_calendars(pool).await? {
        return Err(Fallback("visible account calendars"));
    }

    // Resolve valid course_ids, group_ids, user_ids
    let student_courses: Vec<i64> = if include_concluded {
        db::all_course_ids(pool, target_user).await?
    } else {
        db::participating_student_course_ids(pool, target_user).await?
    };
    let student_course_set: HashSet<i64> = student_courses.iter().copied().collect();
    let user_groups: Vec<i64> = db::group_ids_for_todo_lists(pool, target_user).await?;
    let user_group_set: HashSet<i64> = user_groups.iter().copied().collect();

    let (course_ids, group_ids, user_ids) = if has_context_codes {
        let mut req_courses = Vec::new();
        let mut req_groups = Vec::new();
        let mut req_users = Vec::new();
        for code in &raw_context_codes {
            if let Some(rest) = code.strip_prefix("course_") {
                req_courses.push(parse_local_id(rest)?);
            } else if let Some(rest) = code.strip_prefix("group_") {
                req_groups.push(parse_local_id(rest)?);
            } else if let Some(rest) = code.strip_prefix("user_") {
                req_users.push(parse_local_id(rest)?);
            } else if code.starts_with("account_") {
                return Err(Fallback("account context_code in planner"));
            }
        }
        let valid_courses: Vec<i64> = req_courses
            .iter()
            .copied()
            .filter(|c| student_course_set.contains(c))
            .collect();
        let missing_courses: Vec<i64> = req_courses
            .iter()
            .copied()
            .filter(|c| !student_course_set.contains(c))
            .collect();
        let valid_groups: Vec<i64> = req_groups
            .iter()
            .copied()
            .filter(|g| user_group_set.contains(g))
            .collect();
        let missing_groups: Vec<i64> = req_groups
            .iter()
            .copied()
            .filter(|g| !user_group_set.contains(g))
            .collect();
        let valid_users: Vec<i64> = req_users.iter().copied().filter(|&u| u == target_user).collect();
        let missing_users: Vec<i64> = req_users.iter().copied().filter(|&u| u != target_user).collect();
        if !missing_courses.is_empty() || !missing_groups.is_empty() || !missing_users.is_empty() {
            return Err(Fallback("planner deep permission check on requested contexts"));
        }
        (valid_courses, valid_groups, valid_users)
    } else if include_all_courses && target_user != me {
        let obs_cids: HashSet<i64> = db::observer_course_ids(pool, me, target_user)
            .await?
            .into_iter()
            .collect();
        let cids: Vec<i64> = student_courses
            .into_iter()
            .filter(|c| obs_cids.contains(c))
            .collect();
        (cids, user_groups, vec![target_user])
    } else {
        (student_courses, user_groups, vec![target_user])
    };

    let mut context_codes: Vec<String> = course_ids.iter().map(|c| format!("course_{c}")).collect();
    context_codes.extend(group_ids.iter().map(|g| format!("group_{g}")));
    context_codes.extend(user_ids.iter().map(|u| format!("user_{u}")));

    let per_page: usize = call
        .params
        .get("per_page")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(10)
        .clamp(1, 100) as usize;
    let descending = call.params.get("order") == Some("desc");

    let base_url = match path_user_id {
        Some(_) => format!("{}/api/v1/users/{target_user}/planner/items", call.origin),
        None => format!("{}/api/v1/planner/items", call.origin),
    };

    let build_empty_link = || {
        let query = call
            .params
            .to_query(&["page", "per_page", "access_token", "api_key"]);
        let prefix = if query.is_empty() {
            format!("{base_url}?")
        } else {
            format!("{base_url}?{query}&")
        };
        format!(
            "<{prefix}page=first&per_page={per_page}>; rel=\"current\",<{prefix}page=first&per_page={per_page}>; rel=\"first\",<{prefix}page=first&per_page={per_page}>; rel=\"last\""
        )
    };

    // Handle filter=new_activity
    if filter.as_deref() == Some("new_activity") {
        if db::planner_new_activity_exists(pool, target_user, &course_ids, &group_ids, start_date, end_date).await? {
            return Err(Fallback("planner new_activity items"));
        }
        return Ok(api::with_link(call.json(json!([])), &build_empty_link()));
    }

    if filter.as_deref() == Some("ungraded_todo_items") {
        let presence = db::planner_range_presence(
            pool,
            target_user,
            &course_ids,
            &group_ids,
            &context_codes,
            start_date,
            end_date,
        )
        .await?;
        if presence.has_wiki_pages || presence.has_discussion_topics {
            return Err(Fallback("planner ungraded_todo_items non-empty"));
        }
        return Ok(api::with_link(call.json(json!([])), &build_empty_link()));
    }

    // Standard planner items (default, incomplete_items, complete_items)
    let presence = db::planner_range_presence(
        pool,
        target_user,
        &course_ids,
        &group_ids,
        &context_codes,
        start_date,
        end_date,
    )
    .await?;

    if presence.has_assignments
        || presence.has_quizzes
        || presence.has_wiki_pages
        || presence.has_discussion_topics
        || presence.has_calendar_events
        || presence.has_assessment_requests
    {
        return Err(Fallback("planner non-note items in range"));
    }

    // Check planner notes in range — we own PlannerNote and can serialize it cleanly!
    let include_null_course = !user_ids.is_empty();
    let mut notes = db::planner_notes_for_planner(
        pool,
        target_user,
        &course_ids,
        include_null_course,
        start_date,
        end_date,
        filter.as_deref(),
    )
    .await?;

    if descending {
        notes.reverse();
    }
    if notes.len() > per_page {
        return Err(Fallback("planner notes multi-page bookmark"));
    }

    if notes.is_empty() {
        return Ok(api::with_link(call.json(json!([])), &build_empty_link()));
    }

    let overrides: HashMap<i64, PlannerOverrideRow> = db::all_planner_overrides_for_user(pool, target_user)
        .await?
        .into_iter()
        .filter(|o| o.plannable_type == "PlannerNote")
        .map(|o| (o.plannable_id, o))
        .collect();
    let note_cids: Vec<i64> = notes.iter().filter_map(|n| n.course_id).collect();
    let cinfo: HashMap<i64, (Option<String>, Option<String>)> = db::course_basic_info(pool, &note_cids)
        .await?
        .into_iter()
        .map(|(id, name, settings, ..)| (id, (name, settings)))
        .collect();
    let user_row = db::user_prefs(pool, target_user).await?.ok_or(Fallback("user row"))?;
    let prefs = decode_prefs_hash(user_row.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, target_user, &prefs).await?;

    let mut out = Vec::with_capacity(notes.len());
    for n in &notes {
        let mut item = Map::new();
        item.insert("plannable_id".into(), json!(n.id));
        let ov_val = overrides
            .get(&n.id)
            .map(|ov| planner_override_json(ov, None, None))
            .unwrap_or(Value::Null);
        item.insert("planner_override".into(), ov_val);
        item.insert("plannable_type".into(), json!("planner_note"));
        item.insert("new_activity".into(), json!(false));
        item.insert("submissions".into(), json!(false));
        item.insert("plannable_date".into(), opt_time(n.todo_date.or(Some(n.created_at))));

        let mut plannable = Map::new();
        plannable.insert("id".into(), json!(n.id));
        plannable.insert("title".into(), json!(n.title));
        plannable.insert("course_id".into(), json!(n.course_id));
        plannable.insert("todo_date".into(), opt_time(n.todo_date));
        plannable.insert("details".into(), json!(n.details));
        plannable.insert("created_at".into(), json!(fmt_time(n.created_at)));
        plannable.insert("updated_at".into(), json!(fmt_time(n.updated_at)));
        plannable.insert("user_id".into(), json!(n.user_id));
        item.insert("plannable".into(), Value::Object(plannable));

        if let Some(cid) = n.course_id {
            if let Some((cname, csettings)) = cinfo.get(&cid) {
                let settings = canvas_policy::facts::Settings::parse(csettings.as_deref());
                if settings
                    .get("image_id")
                    .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
                {
                    return Err(Fallback("course image attachment"));
                }
                let img = settings
                    .get("image_url")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let display_name = nicks
                    .get(&cid)
                    .cloned()
                    .or_else(|| cname.clone());
                item.insert("context_name".into(), json!(display_name));
                item.insert("context_image".into(), json!(img));
            }
        }
        out.push(Value::Object(item));
    }

    Ok(api::with_link(call.json(Value::Array(out)), &build_empty_link()))
}

// ============================================================================
// Planner Notes: index, show, create, update, destroy
// ============================================================================

pub async fn notes_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, notes_index_action).await
}

async fn notes_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    ensure_utc_timezone(&call, me).await?;
    let pool = call.ctx.app.db.default_pool();

    let raw_codes = ruby_array(&call.params, "context_codes");
    let course_filter = if !raw_codes.is_empty() {
        let mut cids = Vec::new();
        let my_code = format!("user_{me}");
        let mut include_null = false;
        for code in &raw_codes {
            if code == &my_code {
                include_null = true;
            } else if let Some(rest) = code.strip_prefix("course_") {
                if let Ok(cid) = parse_local_id(rest) {
                    cids.push(cid);
                }
            }
        }
        let accessible = if cids.is_empty() {
            vec![]
        } else {
            let existing: Vec<i64> = db::course_basic_info(pool, &cids)
                .await?
                .into_iter()
                .filter(|(_, _, _, _, _, ws)| ws != "deleted")
                .map(|(id, ..)| id)
                .collect();
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: existing.iter().copied().map(CourseId).collect(),
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| {
                existing
                    .iter()
                    .copied()
                    .filter(|cid| p.grants(&p.facts.courses[&CourseId(*cid)], Some(UserId(me)), "read"))
                    .collect::<Vec<_>>()
            })
            .await?
        };
        Some((accessible, include_null))
    } else {
        None
    };

    let start_at = match parse_planner_date("start_date", call.params.get("start_date"), None, false) {
        Ok(d) => d,
        Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
    };
    let end_at = match parse_planner_date("end_date", call.params.get("end_date"), None, true) {
        Ok(d) => d,
        Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
    };

    let filter_ref = course_filter.as_ref().map(|(v, b)| (v.as_slice(), *b));
    let notes = db::list_planner_notes(pool, me, filter_ref, start_at, end_at).await?;
    let mut out = Vec::with_capacity(notes.len());
    for n in &notes {
        out.push(planner_note_json(n, &call.origin)?);
    }
    Ok(call.json(Value::Array(out)))
}

pub async fn notes_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| notes_show_action(call, id)).await
}

async fn notes_show_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(note) = db::find_planner_note(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(planner_note_json(&note, &call.origin)?))
}

pub async fn notes_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, notes_create_action).await
}

async fn notes_create_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    ensure_utc_timezone(&call, me).await?;
    if call.params.get("linked_object_id").is_some() {
        return Err(Fallback("planner_note create with linked_object"));
    }
    let pool = call.ctx.app.db.default_pool();

    let course_id = match param_opt_str(&call, "course_id") {
        None => None,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => {
            let cid = parse_local_id(&s)?;
            let Some((_, _, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            if ws == "deleted" {
                return Ok(call.error(ApiError::NotFound));
            }
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(cid)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let ok = perm
                .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
                .await?;
            if !ok {
                return Ok(unauthorized(&call));
            }
            Some(cid)
        }
    };

    let title = param_opt_str(&call, "title").unwrap_or_default();
    let details = param_opt_str(&call, "details");
    let todo_raw = param_opt_str(&call, "todo_date");
    let todo_date = match parse_planner_date("todo_date", todo_raw.as_deref(), None, false) {
        Ok(Some(dt)) => dt,
        _ => return Err(Fallback("planner_note validation error")),
    };
    if title.trim().is_empty() {
        return Err(Fallback("planner_note validation error"));
    }

    let now = call.ctx.clock.now_naive();
    let note = db::create_planner_note(
        pool,
        me,
        &title,
        details.as_deref(),
        course_id,
        todo_date,
        None,
        None,
        now,
    )
    .await?;
    Ok(call
        .enc
        .render(StatusCode::CREATED, planner_note_json(&note, &call.origin)?))
}

pub async fn notes_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| notes_update_action(call, id)).await
}

async fn notes_update_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    ensure_utc_timezone(&call, me).await?;
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(note) = db::find_planner_note(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut course_id = note.course_id;
    if has_param(&call, "course_id") {
        let new_cid_str = param_opt_str(&call, "course_id");
        let new_cid = match new_cid_str.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(s) => Some(parse_local_id(s)?),
            None => None,
        };
        if note.linked_object_id.is_some() && note.course_id != new_cid {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "course_id cannot be changed for linked planner notes" }),
            )));
        }
        if let Some(cid) = new_cid {
            let Some((_, _, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            if ws == "deleted" {
                return Ok(call.error(ApiError::NotFound));
            }
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(cid)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let ok = perm
                .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
                .await?;
            if !ok {
                return Ok(unauthorized(&call));
            }
        }
        course_id = new_cid;
    }

    let title = if has_param(&call, "title") {
        param_opt_str(&call, "title").unwrap_or_default()
    } else {
        note.title.clone().unwrap_or_default()
    };
    if title.trim().is_empty() {
        return Err(Fallback("planner_note validation error"));
    }
    let details = if has_param(&call, "details") {
        param_opt_str(&call, "details")
    } else {
        note.details.clone()
    };
    let todo_date = if has_param(&call, "todo_date") {
        let raw = param_opt_str(&call, "todo_date");
        match parse_planner_date("todo_date", raw.as_deref(), None, false) {
            Ok(Some(dt)) => dt,
            _ => return Err(Fallback("planner_note validation error")),
        }
    } else {
        note.todo_date.ok_or(Fallback("planner_note missing todo_date"))?
    };

    let updated = db::update_planner_note(
        pool,
        id,
        &title,
        details.as_deref(),
        course_id,
        todo_date,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(planner_note_json(&updated, &call.origin)?))
}

pub async fn notes_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| notes_destroy_action(call, id)).await
}

async fn notes_destroy_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_planner_note(pool, me, id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let deleted = db::soft_delete_planner_note(pool, id, call.ctx.clock.now_naive()).await?;
    Ok(call.json(planner_note_json(&deleted, &call.origin)?))
}

// ============================================================================
// Planner Overrides: index, show, create, update, destroy
// ============================================================================

pub async fn overrides_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, overrides_index_action).await
}

async fn overrides_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let rows = db::list_planner_overrides(pool, me).await?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let mut out = Vec::new();
    for ov in page.slice(&rows) {
        let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
        let (type_ov, assign_id) = meta
            .as_ref()
            .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
            .unwrap_or((None, None));
        out.push(planner_override_json(ov, type_ov, assign_id));
    }
    let base = format!("{}/api/v1/planner/overrides", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

pub async fn overrides_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| overrides_show_action(call, id)).await
}

async fn overrides_show_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    let (type_ov, assign_id) = meta
        .as_ref()
        .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
        .unwrap_or((None, None));
    Ok(call.json(planner_override_json(&ov, type_ov, assign_id)))
}

pub async fn overrides_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, overrides_create_action).await
}

async fn overrides_create_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let Some(ptype_str) = param_opt_str(&call, "plannable_type") else {
        return Err(Fallback("missing plannable_type"));
    };
    let Some(ruby_class) = plannable_type_to_class(&ptype_str) else {
        return Err(Fallback("invalid plannable_type"));
    };
    let Some(pid_str) = param_opt_str(&call, "plannable_id") else {
        return Err(Fallback("missing plannable_id"));
    };
    let pid = parse_local_id(&pid_str)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(meta) = db::resolve_plannable_for_override(pool, ruby_class, pid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if meta.has_module_tag {
        return Err(Fallback("planner_override sync_module_requirement_done"));
    }
    let marked_complete = value_to_bool(&call.params, "marked_complete");
    let dismissed = value_to_bool(&call.params, "dismissed");
    let now = call.ctx.clock.now_naive();
    match db::create_planner_override(
        pool,
        me,
        &meta.canonical_type,
        meta.canonical_id,
        marked_complete,
        dismissed,
        now,
    )
    .await
    {
        Ok(ov) => Ok(call.enc.render(
            StatusCode::CREATED,
            planner_override_json(&ov, meta.json_type_override.as_deref(), meta.associated_assignment_id),
        )),
        Err(canvas_db::Error::Database(e)) if e.is_unique_violation() => Err(Fallback("planner_override duplicate")),
        Err(e) => Err(e.into()),
    }
}

pub async fn overrides_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| overrides_update_action(call, id)).await
}

async fn overrides_update_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    if meta.as_ref().is_some_and(|m| m.has_module_tag) {
        return Err(Fallback("planner_override sync_module_requirement_done"));
    }
    let marked_complete = value_to_bool(&call.params, "marked_complete");
    let dismissed = value_to_bool(&call.params, "dismissed");
    let updated = db::update_planner_override(pool, id, marked_complete, dismissed, call.ctx.clock.now_naive()).await?;
    let (type_ov, assign_id) = meta
        .as_ref()
        .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
        .unwrap_or((None, None));
    Ok(call.json(planner_override_json(&updated, type_ov, assign_id)))
}

pub async fn overrides_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| overrides_destroy_action(call, id)).await
}

async fn overrides_destroy_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    let deleted = db::soft_delete_planner_override(pool, id, call.ctx.clock.now_naive()).await?;
    let (type_ov, assign_id) = meta
        .as_ref()
        .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
        .unwrap_or((None, None));
    Ok(call.json(planner_override_json(&deleted, type_ov, assign_id)))
}

fn has_param(call: &Call, key: &str) -> bool {
    call.params.has(key)
}

fn param_opt_str(call: &Call, key: &str) -> Option<String> {
    call.params.get(key).map(str::to_string)
}
