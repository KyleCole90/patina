//! Activity stream, missing submissions, todo items/ignores, upcoming events, and history.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::dashboard_rows::{self as db, AssetUserAccessRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use chrono::Duration;
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, decode_prefs_hash, fmt_time, parse_local_id, parse_user_param,
    read_all_nicknames, require_user, ruby_array, unauthorized, value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

// ============================================================================
// Activity stream summary: courses#activity_stream_summary & users#activity_stream_summary
// ============================================================================

pub async fn course_stream_summary(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| course_stream_summary_action(call, course_id)).await
}

async fn course_stream_summary_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let cid = parse_local_id(&raw_cid)?;
    let pool = call.ctx.app.db.default_pool();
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
    let summary = build_stream_summary(pool, me, Some(("Course", cid)), None).await?;
    Ok(call.json(Value::Array(summary)))
}

pub async fn user_stream_summary(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, user_stream_summary_action).await
}

async fn user_stream_summary_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let active_courses = if value_to_bool(&call.params, "only_active_courses") {
        Some(db::participating_course_ids(pool, me).await?)
    } else {
        None
    };
    let summary = build_stream_summary(pool, me, None, active_courses.as_deref()).await?;
    Ok(call.json(Value::Array(summary)))
}

async fn build_stream_summary(
    pool: &canvas_db::PgPool,
    user_id: i64,
    context: Option<(&str, i64)>,
    only_active_courses: Option<&[i64]>,
) -> Result<Vec<Value>, Fallback> {
    let (rows, ann_rows) = db::stream_summary_counts(pool, user_id, context, only_active_courses).await?;

    let mut full: BTreeMap<(String, Option<String>, String), i64> = BTreeMap::new();
    for r in rows {
        *full
            .entry((r.asset_type, r.notification_category, r.workflow_state))
            .or_insert(0) += r.count;
    }
    for (wf_state, ann_count) in ann_rows {
        full.insert(("Announcement".into(), None, wf_state.clone()), ann_count);
        if let Some(dt_entry) = full.get_mut(&("DiscussionTopic".into(), None, wf_state)) {
            *dt_entry -= ann_count;
        }
    }

    let mut totals: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();
    let mut unreads: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();
    for ((atype, cat, wf), count) in full {
        let key = (atype, cat);
        if wf == "unread" {
            *unreads.entry(key.clone()).or_insert(0) += count;
        }
        *totals.entry(key).or_insert(0) += count;
    }

    let mut items: Vec<(String, Value)> = totals
        .into_iter()
        .map(|((atype, cat), count)| {
            let unread = unreads.get(&(atype.clone(), cat.clone())).copied().unwrap_or(0);
            let mut m = Map::new();
            m.insert("type".into(), json!(atype));
            m.insert("notification_category".into(), json!(cat));
            m.insert("count".into(), json!(count));
            m.insert("unread_count".into(), json!(unread));
            (atype, Value::Object(m))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items.into_iter().map(|(_, v)| v).collect())
}

// ============================================================================
// Activity stream list & hide actions
// ============================================================================

pub async fn user_activity_stream(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, user_activity_stream_action).await
}

async fn user_activity_stream_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    if call.params.get("context_code").is_some()
        || call.params.get("asset_type").is_some()
        || !call.params.list("asset_type").is_empty()
        || call.params.get("notification_categories").is_some()
        || !call.params.list("notification_categories").is_empty()
    {
        return Err(Fallback("activity_stream filtered query"));
    }
    let active_courses = if value_to_bool(&call.params, "only_active_courses") {
        Some(db::participating_course_ids(pool, me).await?)
    } else {
        None
    };
    if db::has_visible_stream_items(pool, me, None, active_courses.as_deref()).await? {
        return Err(Fallback("activity_stream non-empty stream_item_json"));
    }
    // Empty paginated response (default_per_page: 21)
    let per_page = call
        .params
        .get("per_page")
        .map_or(21, crate::api::paginate::ruby_to_i)
        .clamp(1, 100);
    let page = Page {
        current: call.params.get("page").map_or(1, |p| crate::api::paginate::ruby_to_i(p) as i128),
        per_page,
        total: 0,
    };
    if page.current < 1 {
        return Ok(call.error(ApiError::NotFound));
    }
    let base = format!("{}/api/v1/users/self/activity_stream", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(json!([])), &link))
}

pub async fn ignore_stream_item(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| ignore_stream_item_action(call, id)).await
}

async fn ignore_stream_item_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let sid = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    db::hide_stream_item(pool, me, sid).await?;
    Ok(call.json(json!({ "hidden": true })))
}

pub async fn ignore_all_stream_items(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, ignore_all_stream_items_action).await
}

async fn ignore_all_stream_items_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    db::hide_all_stream_items(pool, me).await?;
    Ok(call.json(json!({ "hidden": true })))
}

// ============================================================================
// Missing submissions: GET /api/v1/users/:user_id/missing_submissions
// ============================================================================

pub async fn missing_submissions(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| missing_submissions_action(call, user_id)).await
}

async fn missing_submissions_action(call: Call, raw_uid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let req_uid = parse_user_param(&raw_uid, me)?;
    if db::user_prefs(pool, req_uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if req_uid != me {
        let scope = GroupScope {
            users: vec![UserId(me), UserId(req_uid)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let ok = perm
            .ask(|p| p.grants(&p.facts.users[&UserId(req_uid)], Some(UserId(me)), "read"))
            .await?;
        if !ok {
            return Ok(unauthorized(&call));
        }
    }

    let raw_cids = ruby_array(&call.params, "course_ids");
    let mut included_cids: Vec<i64> = Vec::new();
    for raw in &raw_cids {
        included_cids.push(parse_local_id(raw)?);
    }
    if !included_cids.is_empty() {
        let existing: HashSet<i64> = db::course_basic_info(pool, &included_cids)
            .await?
            .into_iter()
            .filter(|(_, _, _, _, _, ws)| ws != "deleted")
            .map(|(id, ..)| id)
            .collect();
        included_cids.retain(|id| existing.contains(id));
    }

    let target_user = if let Some(obs_str) = call.params.get("observed_user_id") {
        if included_cids.is_empty() {
            return Ok(unauthorized(&call));
        }
        let obs_id = parse_local_id(obs_str)?;
        if db::user_prefs(pool, obs_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        let valid_obs: HashSet<i64> = db::observer_course_ids(pool, me, obs_id).await?.into_iter().collect();
        included_cids.retain(|id| valid_obs.contains(id));
        if included_cids.is_empty() {
            return Ok(unauthorized(&call));
        }
        obs_id
    } else {
        req_uid
    };

    let mut course_ids = db::participating_student_course_ids(pool, target_user).await?;
    if !included_cids.is_empty() {
        let inc_set: HashSet<i64> = included_cids.into_iter().collect();
        course_ids.retain(|id| inc_set.contains(id));
    }

    let filters = ruby_array(&call.params, "filter");
    let only_submittable = filters.iter().any(|s| s == "submittable");
    let count = db::missing_submissions_count(
        pool,
        target_user,
        &course_ids,
        only_submittable,
        call.ctx.clock.now_naive(),
    )
    .await?;

    if count > 0 {
        return Err(Fallback("missing_submissions assignment_json"));
    }

    let Some(page) = Page::from_params(&call.params, 0) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let base = format!("{}/api/v1/users/{raw_uid}/missing_submissions", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(json!([])), &link))
}

// ============================================================================
// Todo items, count, ignore_item, upcoming_events
// ============================================================================

pub async fn todo_items(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, todo_items_action).await
}

async fn todo_items_action(call: Call) -> Outcome {
    let _me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    Err(Fallback("todo_items assignment_json"))
}

pub async fn todo_item_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, todo_item_count_action).await
}

async fn todo_item_count_action(call: Call) -> Outcome {
    let _me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    Err(Fallback("todo_item_count needs_grading/submitting scopes"))
}

pub async fn upcoming_events(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, upcoming_events_action).await
}

async fn upcoming_events_action(call: Call) -> Outcome {
    let _me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    Err(Fallback("upcoming_events event_json"))
}

pub async fn ignore_item(
    State(app): State<AppState>,
    Path((asset_string, purpose)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| ignore_item_action(call, asset_string, purpose)).await
}

async fn ignore_item_action(call: Call, asset_string: String, purpose: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if !matches!(purpose.as_str(), "grading" | "submitting" | "reviewing" | "moderation") {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "ignored": false }),
        )));
    }
    let (asset_type, raw_id) = if let Some(id) = asset_string.strip_prefix("assignment_") {
        ("Assignment", id)
    } else if let Some(id) = asset_string.strip_prefix("assessment_request_") {
        ("AssessmentRequest", id)
    } else if let Some(id) = asset_string.strip_prefix("quiz_") {
        ("Quizzes::Quiz", id)
    } else if let Some(id) = asset_string.strip_prefix("sub_assignment_") {
        ("SubAssignment", id)
    } else if let Some(id) = asset_string.strip_prefix("peer_review_sub_assignment_") {
        ("PeerReviewSubAssignment", id)
    } else {
        return Err(Fallback("unknown ignore asset_string"));
    };
    let aid = parse_local_id(raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    if !db::asset_exists_for_ignore(pool, asset_type, aid).await? {
        return Err(Fallback("ignore asset not found"));
    }
    let permanent = call.params.get("permanent") == Some("1");
    let now = call.ctx.clock.now_naive();
    db::upsert_ignore(pool, me, asset_type, aid, &purpose, permanent, now).await?;
    db::touch_user(pool, me, now).await?;
    Ok(call.json(json!({ "ignored": true })))
}

// ============================================================================
// History: GET /api/v1/users/:user_id/history
// ============================================================================

pub async fn history_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| history_index_action(call, user_id)).await
}

async fn history_index_action(call: Call, raw_uid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    // If PV4 plugin is enabled in settings, fallback to Rails.
    if canvas_db::settings::get(pool, "pv4_base_url")
        .await?
        .is_some_and(|v| !v.trim().is_empty())
    {
        return Err(Fallback("pv4 page views service"));
    }
    let target_id = parse_user_param(&raw_uid, me)?;
    if db::user_prefs(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let ok = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !ok {
        return Ok(unauthorized(&call));
    }

    let current_page = match call.params.get("page") {
        None | Some("") => 1_i64,
        Some(p) => {
            let n = crate::api::paginate::ruby_to_i(p);
            if n < 1 {
                return Ok(call.error(ApiError::NotFound));
            }
            n
        }
    };
    let per_page = 100_i64;
    let offset = (current_page - 1).saturating_mul(per_page);
    let oldest = call.ctx.clock.now_naive() - Duration::days(21);
    let mut pvs = db::history_page_views(pool, target_id, oldest, per_page + 1, offset).await?;
    let has_next = pvs.len() > per_page as usize;
    pvs.truncate(per_page as usize);

    let filtered: Vec<_> = pvs
        .into_iter()
        .filter(|pv| {
            pv.asset_user_access_id.is_some()
                && pv.real_user_id.is_none()
                && pv.url.as_deref().is_some_and(include_history_url)
        })
        .collect();

    let aua_ids: Vec<i64> = filtered
        .iter()
        .filter_map(|pv| pv.asset_user_access_id)
        .collect();
    let auas: HashMap<i64, AssetUserAccessRow> = db::asset_user_accesses_by_ids(pool, &aua_ids)
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();

    // Preload context names + user nicknames.
    let mut cids = Vec::new();
    let mut gids = Vec::new();
    let mut aids = Vec::new();
    let mut uids = Vec::new();
    for aua in auas.values() {
        // If display_name == asset_code, Rails tries to repair it by loading the asset.
        if aua.display_name.is_some() && aua.display_name == aua.asset_code {
            return Err(Fallback("AssetUserAccess display_name repair"));
        }
        match (aua.context_type.as_deref(), aua.context_id) {
            (Some("Course"), Some(id)) => cids.push(id),
            (Some("Group"), Some(id)) => gids.push(id),
            (Some("Account"), Some(id)) => aids.push(id),
            (Some("User"), Some(id)) => uids.push(id),
            _ => {}
        }
    }
    let cnames: HashMap<i64, Option<String>> = db::course_names(pool, &cids).await?.into_iter().collect();
    let gnames: HashMap<i64, Option<String>> = db::group_names(pool, &gids).await?.into_iter().collect();
    let anames: HashMap<i64, Option<String>> = db::account_names(pool, &aids).await?.into_iter().collect();
    let unames: HashMap<i64, Option<String>> = db::user_names(pool, &uids).await?.into_iter().collect();

    let viewer_row = db::user_prefs(pool, me).await?.ok_or(Fallback("user row"))?;
    let viewer_prefs = decode_prefs_hash(viewer_row.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &viewer_prefs).await?;

    let mut out = Vec::new();
    for pv in &filtered {
        let Some(aua_id) = pv.asset_user_access_id else { continue };
        let Some(aua) = auas.get(&aua_id) else { continue };

        let url_raw = pv.url.as_deref().unwrap_or("");
        let visited_url = if aua.asset_category.as_deref() == Some("files") && url_raw.contains("verifier") {
            strip_verifier_param(url_raw)
        } else {
            url_raw.to_string()
        };

        let (icon, readable_cat) = aua_icon_and_category(aua.asset_category.as_deref());
        let readable_name = aua_readable_name(aua, pool).await?;
        let context_name = match (aua.context_type.as_deref(), aua.context_id) {
            (Some("Course"), Some(cid)) => nicks
                .get(&cid)
                .cloned()
                .or_else(|| cnames.get(&cid).cloned().flatten()),
            (Some("Group"), Some(gid)) => gnames.get(&gid).cloned().flatten(),
            (Some("Account"), Some(aid)) => anames.get(&aid).cloned().flatten(),
            (Some("User"), Some(uid)) => unames.get(&uid).cloned().flatten(),
            _ => None,
        };

        let mut m = Map::new();
        m.insert("asset_code".into(), json!(aua.asset_code));
        m.insert("context_type".into(), json!(aua.context_type));
        m.insert("context_id".into(), json!(aua.context_id));
        m.insert("visited_at".into(), json!(fmt_time(pv.created_at)));
        m.insert("visited_url".into(), json!(visited_url));
        m.insert("interaction_seconds".into(), json!(pv.interaction_seconds));
        m.insert("asset_icon".into(), json!(icon));
        m.insert("asset_readable_category".into(), json!(readable_cat));
        m.insert("asset_name".into(), json!(readable_name));
        m.insert("context_name".into(), json!(context_name));
        out.push(Value::Object(m));
    }

    // Build Link header with total_entries: nil (no `last` rel).
    let base = format!("{}/api/v1/users/{target_id}/history", call.origin);
    let query = call
        .params
        .to_query(&["page", "per_page", "access_token", "api_key"]);
    let prefix = if query.is_empty() {
        format!("{base}?")
    } else {
        format!("{base}?{query}&")
    };
    let mut links = vec![format!("<{prefix}page={current_page}&per_page={per_page}>; rel=\"current\"")];
    if has_next {
        links.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"next\"", current_page + 1));
    }
    if current_page > 1 {
        links.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"prev\"", current_page - 1));
    }
    links.push(format!("<{prefix}page=1&per_page={per_page}>; rel=\"first\""));
    if !has_next {
        links.push(format!("<{prefix}page={current_page}&per_page={per_page}>; rel=\"last\""));
    }
    let link = links.join(",");

    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

fn include_history_url(raw: &str) -> bool {
    // Reject strings Ruby's URI.parse rejects (whitespace, control chars, invalid URI chars).
    if raw.bytes().any(|b| {
        b <= 0x20 || b >= 0x7f || matches!(b, b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`')
    }) {
        return false;
    }
    // Extract path component from URL (absolute or relative).
    let path = if let Some(rest) = raw.strip_prefix("http://").or_else(|| raw.strip_prefix("https://")) {
        match rest.find('/') {
            Some(i) => &rest[i..],
            None => "/",
        }
    } else {
        raw
    };
    let path = path.split('?').next().unwrap_or(path);
    if path.starts_with("/api/v1/") {
        return false;
    }
    // Check `/files/\d+/download`
    if let Some(pos) = path.find("/files/") {
        let after = &path[pos + 7..];
        let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 && after[digits..].starts_with("/download") {
            return false;
        }
    }
    true
}

fn strip_verifier_param(raw: &str) -> String {
    let Some((base, q)) = raw.split_once('?') else {
        return raw.to_string();
    };
    let (query, frag) = match q.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (q, None),
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let k = pair.split('=').next().unwrap_or("");
            k != "verifier"
        })
        .collect();
    let mut res = base.to_string();
    if !kept.is_empty() {
        res.push('?');
        res.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        res.push('#');
        res.push_str(f);
    }
    res
}

fn aua_icon_and_category(cat: Option<&str>) -> (&'static str, &'static str) {
    match cat {
        Some("announcements") => ("icon-announcement", "Announcement"),
        Some("assignments") => ("icon-assignment", "Assignment"),
        Some("calendar") => ("icon-calendar-month", "Calendar"),
        Some("collaborations") => ("icon-document", "Collaboration"),
        Some("conferences") => ("icon-group", "Conference"),
        Some("external_tools") => ("icon-link", "App"),
        Some("files") => ("icon-download", "File"),
        Some("grades") => ("icon-gradebook", "Grades"),
        Some("home") => ("icon-home", "Home"),
        Some("inbox") => ("icon-message", "Inbox"),
        Some("modules") => ("icon-module", "Module"),
        Some("outcomes") => ("icon-outcomes", "Outcome"),
        Some("pages") => ("icon-document", "Page"),
        Some("quizzes") => ("icon-quiz", "Quiz"),
        Some("roster") => ("icon-user", "People"),
        Some("syllabus") => ("icon-syllabus", "Syllabus"),
        Some("topics") => ("icon-discussion", "Discussion"),
        Some("wiki") => ("icon-document", "Page"),
        _ => ("icon-question", ""),
    }
}

async fn aua_readable_name(aua: &AssetUserAccessRow, pool: &canvas_db::PgPool) -> Result<String, Fallback> {
    let code = aua.asset_code.as_deref().unwrap_or("");
    if let Some((prefix, rest)) = code.split_once(':') {
        if rest.starts_with("course_") && rest[7..].bytes().all(|b| b.is_ascii_digit()) && rest.len() > 7 {
            let label = match prefix {
                "announcements" => "Course Announcements",
                "assignments" => "Course Assignments",
                "calendar_feed" => "Course Calendar",
                "collaborations" => "Course Collaborations",
                "conferences" => "Course Conferences",
                "files" => "Course Files",
                "grades" => "Course Grades",
                "home" => "Course Home",
                "modules" => "Course Modules",
                "outcomes" => "Course Outcomes",
                "pages" => "Course Pages",
                "quizzes" => "Course Quizzes",
                "roster" => "Course People",
                "speed_grader" => "SpeedGrader",
                "syllabus" => "Course Syllabus",
                "topics" => "Course Discussions",
                other => return Ok(format!("Course {}", titleize(other))),
            };
            return Ok(label.to_string());
        }
        if let Some(gid_str) = rest.strip_prefix("group_") {
            if let Ok(gid) = gid_str.parse::<i64>() {
                if !db::group_names(pool, &[gid]).await?.is_empty() {
                    let label = match prefix {
                        "announcements" => "Group Announcements",
                        "calendar_feed" => "Group Calendar",
                        "collaborations" => "Group Collaborations",
                        "conferences" => "Group Conferences",
                        "files" => "Group Files",
                        "home" => "Group Home",
                        "pages" => "Group Pages",
                        "roster" => "Group People",
                        "topics" => "Group Discussions",
                        other => return Ok(format!("Group {}", titleize(other))),
                    };
                    return Ok(label.to_string());
                }
            }
        }
        if rest.starts_with("user_") && rest[5..].bytes().all(|b| b.is_ascii_digit()) && rest.len() > 5 {
            if prefix == "files" {
                return Ok("User Files".into());
            }
        }
        return Ok(aua.display_name.clone().unwrap_or_default());
    }
    let dn = aua.display_name.as_deref().unwrap_or("");
    let prefix = format!("{code} - ");
    Ok(dn.replace(&prefix, ""))
}

fn titleize(s: &str) -> String {
    s.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
