//! Planner API: `planner#index`, `planner_notes#{index,show,create,update,destroy}`,
//! and `planner_overrides#{index,show,create,update,destroy}`.

use std::collections::{BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use canvas_db::calendar_rows::CalendarEventRow;
use canvas_db::dashboard_rows::{
    self as db, PlannerAssignmentRow, PlannerDiscussionRow, PlannerFeedbackCommentRow,
    PlannerNoteRow, PlannerOverrideRow, PlannerQuizRow, PlannerSubAssignmentRow,
    PlannerSubStatusRow, PlannerSubmittableDiscussionRow, PlannerUngradedQuizRow,
    PlannerWikiPageRow,
};
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::View;
use chrono::{Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, check_limited_access_for_students, decode_prefs_hash, fmt_time, opt_time,
    parse_planner_date_in_tz, read_all_nicknames, require_user,
    resolve_course_image, ruby_array, unauthorized, value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::policy_flags::PolicyFlags;
use crate::routes::calendar::assignments_cal::{CwCalPerm, encryption_key, jwt_encryption_key};
use crate::routes::calendar::json::calendar_url_for;
use crate::routes::calendar::tz::CalTz;
use crate::routes::calendar::{ContextRef, user_section_context_codes};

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

/// `planner_note_json`. `req_id` is the request's `:id` path parameter,
/// which `url_for` recalls into a failed route's options.
fn planner_note_json(note: &PlannerNoteRow, origin: &str, req_id: Option<&str>) -> Result<Value, Fallback> {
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
        // `note.linked_object_type.constantize`
        let api_type = linked_object_api_type(ltype).map(|(kind, _)| kind);
        // linked_object_urls derives the helper from the model's table.
        // The inverse API type can be nil even when both routes exist.
        let segment = match ltype {
            "Assignment" | "SubAssignment" | "PeerReviewSubAssignment" => "assignments",
            "DiscussionTopic" | "Announcement" => "discussion_topics",
            "WikiPage" => "pages",
            "Quizzes::Quiz" => "quizzes",
            "User" => "users",
            "AssignmentGroup" => "assignment_groups",
            "ContextModule" => "modules",
            _ => {
                check_linked_class(ltype, false)?;
                let helper = if ltype == "Attachment" {
                    "course_attachment_url".to_string()
                } else {
                    format!("api_v1_course_{}_url", crate::inflector::underscore(ltype))
                };
                return Err(Fallback::raised("NoMethodError",
                    format!("undefined method '{helper}' for an instance of PlannerNotesController")));
            }
        };
        let Some(cid) = note.course_id else {
            return Err(linked_route_error(ltype, lid, req_id));
        };
        let id = if ltype == "WikiPage" { format!("page_id:{lid}") } else { lid.to_string() };
        let path = format!("/courses/{cid}/{segment}/{id}");
        let api_url = format!("{origin}/api/v1{path}");
        let html_url = format!("{origin}{path}");
        m.insert("linked_object_id".into(), json!(lid));
        m.insert("linked_object_type".into(), json!(api_type));
        m.insert("linked_object_url".into(), json!(api_url));
        m.insert("linked_object_html_url".into(), json!(html_url));
    }
    Ok(Value::Object(m))
}

/// Planner items preload the association through PlannerNote, whereas
/// the note serializer calls constantize on the stored string directly.
fn check_linked_class(name: &str, preload: bool) -> Result<(), Fallback> {
    match name {
        "User" | "Account" | "Course" | "Group" | "CalendarEvent" | "Submission"
        | "AssignmentGroup" | "ContextModule" | "Attachment" | "SubAssignment"
        | "PeerReviewSubAssignment" | "PlannerNote" | "Enrollment" | "DiscussionEntry"
        | "AssignmentOverride" | "AssessmentRequest" | "Rubric" | "Folder" => Ok(()),
        "Module" | "Class" | "String" | "Object" | "Array" | "Hash" => {
            if preload { return Ok(()); }
            Err(Fallback::raised("NoMethodError", format!("undefined method 'table_name' for class {name}")))
        }
        _ if super::activity::is_constant_path(name) => {
            let scope = if preload && !name.starts_with("::") { "PlannerNote::" } else { "" };
            Err(Fallback::raised("NameError", format!("uninitialized constant {scope}{name}")))
        }
        _ => Err(Fallback::raised("NameError", format!("wrong constant name {name}"))),
    }
}

/// `api_v1_course_*_url(nil, ..)`: the `UrlGenerationError` its options
/// show, keys sorted, with the request's `format` and `:id` recalled.
fn linked_route_error(ltype: &str, lid: i64, req_id: Option<&str>) -> Fallback {
    let req = |m: &mut Vec<(&str, String)>| {
        if let Some(id) = req_id {
            m.push(("id", format!("{:?}", id)));
        }
    };
    let (controller, mut opts): (&str, Vec<(&str, String)>) = match ltype {
        "Assignment" => ("assignments_api", vec![("id", lid.to_string())]),
        "Quizzes::Quiz" => ("quizzes/quizzes_api", vec![("id", lid.to_string())]),
        "WikiPage" => {
            let mut m = Vec::new();
            req(&mut m);
            m.push(("url_or_id", format!("\"page_id:{lid}\"")));
            ("wiki_pages_api", m)
        }
        _ => {
            let mut m = Vec::new();
            req(&mut m);
            m.push(("topic_id", lid.to_string()));
            ("discussion_topics_api", m)
        }
    };
    let mut all = vec![
        ("action", "\"show\"".to_string()),
        ("controller", format!("\"{controller}\"")),
        ("course_id", "nil".to_string()),
        ("format", "\"json\"".to_string()),
    ];
    all.append(&mut opts);
    let shown: Vec<String> = all.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    Fallback::raised(
        "ActionController::UrlGenerationError",
        format!("No route matches {{{}}}, possible unmatched constraints: [:course_id]", shown.join(", ")),
    )
}

pub(crate) fn planner_override_json(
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

async fn resolve_planner_tz(call: &Call, user_id: Option<i64>) -> Result<CalTz, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user_tz = match user_id {
        Some(uid) => db::user_prefs(pool, uid)
            .await?
            .ok_or(Fallback::NOT_FOUND)?
            .time_zone,
        None => None,
    };
    let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    CalTz::for_request(user_tz.as_deref(), root.default_time_zone.as_deref())
}

// ============================================================================
// GET /api/v1/planner/items & /api/v1/users/:user_id/planner/items
// ============================================================================

pub async fn items_index(State(app): State<AppState>, req: Request) -> Response {
    let test_host = if app.test_mode {
        req.headers()
            .get("x-canvas-test-host")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    } else {
        None
    };
    api::serve(app, req, move |call| planner_items_action(call, None, test_host)).await
}

pub async fn user_items_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let test_host = if app.test_mode {
        req.headers()
            .get("x-canvas-test-host")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    } else {
        None
    };
    api::serve(app, req, move |call| {
        planner_items_action(call, Some(user_id), test_host)
    })
    .await
}

#[derive(Clone, Debug)]
pub(super) struct PlannerBookmark {
    pub(super) label: String,
    pub(super) page: String,
    pub(super) leaf: Option<(Option<String>, i64)>,
}

pub(super) fn fmt_bookmark_dt(dt: NaiveDateTime) -> String {
    format!(
        "{}.{:06}",
        dt.format("%Y-%m-%d %H:%M:%S"),
        dt.and_utc().timestamp_subsec_micros()
    )
}

pub(super) fn encode_planner_bookmark(label: &str, dt: Option<NaiveDateTime>, id: i64) -> String {
    let dt_val = match dt {
        Some(d) => Value::String(fmt_bookmark_dt(d)),
        None => Value::Null,
    };
    let json_str = serde_json::to_string(&json!([label, [dt_val, id]])).unwrap();
    format!("bookmark:{}", URL_SAFE_NO_PAD.encode(json_str.as_bytes()))
}

/// `page_to_bookmark` for `BookmarkedCollection.merge`: `Err` is its
/// `InvalidPage`, and a bookmark `CompositeCollection#validate` refuses is
/// the first page.
pub(super) fn decode_planner_bookmark(
    page_param: &str,
) -> Result<Result<Option<PlannerBookmark>, crate::api::ApiError>, Fallback> {
    if page_param == "first" || page_param == "1" {
        return Ok(Ok(None));
    }
    if let Some(tok) = page_param.strip_prefix("bookmark:") {
        // `JSONToken.decode` uses Ruby's lenient `Base64.decode64`; invalid base64/JSON yields no bookmark
        let Some(val) = crate::api::paginate::json_token_decode(tok) else {
            return Ok(Ok(None));
        };
        // `validate`: `[label, leaf]` with a leaf
        let Some(arr) = val.as_array().filter(|a| a.len() == 2 && !a[1].is_null()) else {
            return Ok(Ok(None));
        };
        // CompositeCollection retains the page for links even if a
        // subcollection rejects its leaf and starts from the beginning.
        let label = arr[0].as_str().unwrap_or_default().to_string();
        let leaf = arr[1].as_array().filter(|a| a.len() == 2).and_then(|item| {
            let dt = match &item[0] {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                _ => return None,
            };
            Some((dt, item[1].as_i64()?))
        });
        let page = format!("bookmark:{}", URL_SAFE_NO_PAD.encode(val.to_string()));
        return Ok(Ok(Some(PlannerBookmark { label, page, leaf })));
    }
    if crate::api::paginate::bookmark_page_invalid(page_param) {
        return Ok(Err(crate::api::paginate::invalid_page()));
    }
    Ok(Ok(None))
}

pub(super) fn build_planner_link(
    base_url: &str,
    params: &crate::api::Params,
    current_page: &str,
    next_page: Option<&str>,
    per_page: usize,
) -> String {
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    let prefix = if query.is_empty() {
        format!("{base_url}?")
    } else {
        format!("{base_url}?{query}&")
    };
    let mut parts = Vec::with_capacity(4);
    parts.push(format!(
        "<{prefix}page={current_page}&per_page={per_page}>; rel=\"current\""
    ));
    if let Some(next) = next_page {
        parts.push(format!(
            "<{prefix}page={next}&per_page={per_page}>; rel=\"next\""
        ));
    }
    parts.push(format!(
        "<{prefix}page=first&per_page={per_page}>; rel=\"first\""
    ));
    if next_page.is_none() {
        parts.push(format!(
            "<{prefix}page={current_page}&per_page={per_page}>; rel=\"last\""
        ));
    }
    parts.join(",")
}

pub(super) fn cmp_leaf(
    a_dt: Option<&str>,
    a_id: i64,
    b_dt: Option<&str>,
    b_id: i64,
    descending: bool,
) -> std::cmp::Ordering {
    let ord = a_dt.cmp(&b_dt).then_with(|| a_id.cmp(&b_id));
    if descending { ord.reverse() } else { ord }
}

/// MergeProxy resumes collections up to the cursor after its row.
/// Later collections include rows tied with the cursor.
#[allow(clippy::too_many_arguments)]
fn planner_page<T>(
    call: &Call,
    base: &str,
    entries: &mut Vec<T>,
    labels: &[&str],
    meta: impl Fn(&T) -> (&'static str, usize, Option<NaiveDateTime>, i64),
    current: Option<&PlannerBookmark>,
    descending: bool,
    per_page: usize,
) -> String {
    if let Some(cursor) = current
        && let Some((dt, id)) = &cursor.leaf
        && dt.as_deref().is_none_or(|value| {
            crate::time_parse::zone_parse(&CalTz::utc(), value, call.ctx.clock.now_naive())
                .is_ok_and(|t| t.is_some())
        })
    {
        let start = labels.iter().position(|&l| l == cursor.label);
        entries.retain(|e| {
            let (_, index, time, key) = meta(e);
            let ord = cmp_leaf(time.map(fmt_bookmark_dt).as_deref(), key, dt.as_deref(), *id, descending);
            ord.is_gt() || (ord.is_eq() && start.is_some_and(|i| index > i))
        });
    }
    entries.sort_by(|a, b| {
        let (_, ai, adt, aid) = meta(a);
        let (_, bi, bdt, bid) = meta(b);
        cmp_leaf(adt.map(fmt_bookmark_dt).as_deref(), aid, bdt.map(fmt_bookmark_dt).as_deref(), bid, descending)
            .then_with(|| ai.cmp(&bi))
    });
    let has_more = entries.len() > per_page;
    entries.truncate(per_page);
    let next = entries.last().filter(|_| has_more).map(|e| {
        let (label, _, dt, id) = meta(e);
        encode_planner_bookmark(label, dt, id)
    });
    let page = current.map_or("first", |bm| bm.page.as_str());
    build_planner_link(base, &call.params, page, next.as_deref(), per_page)
}

/// planner_items_json removes Horizon items *after* pagination. Keep
/// the original page boundaries, even when the visible page becomes empty.
async fn hidden_horizon_courses(
    call: &Call,
    courses: &[i64],
    user: Option<i64>,
) -> Result<HashSet<i64>, Fallback> {
    let rows = canvas_db::calendar_rows::courses_by_ids(call.ctx.app.db.default_pool(), courses).await?;
    let candidates: Vec<_> = rows.iter().filter(|r| r.horizon_course == Some(true)).collect();
    let mut hidden = HashSet::new();
    if candidates.is_empty() {
        return Ok(hidden);
    }
    let scope = GroupScope {
        users: user.into_iter().map(UserId).collect(),
        courses: candidates.iter().map(|c| CourseId(c.id)).collect(),
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    for course in candidates {
        let target = Target::account(&perm.env, course.account_id).await?;
        if perm.env.feature_enabled(&target, "horizon_course_setting").await?
            && !perm.ask(|p| p.facts.courses.get(&CourseId(course.id))
                .is_some_and(|c| p.grants(c, user.map(UserId), "read_as_admin"))).await?
        {
            hidden.insert(course.id);
        }
    }
    Ok(hidden)
}

async fn planner_items_action(
    call: Call,
    path_user_id: Option<String>,
    test_host: Option<String>,
) -> Outcome {
    let filter = call.params.get("filter").map(str::to_string);
    let public_access = filter.as_deref() == Some("all_ungraded_todo_items");

    let me_opt: Option<i64> = if public_access {
        match &call.ctx.login {
            None => None,
            Some(l) if l.pseudonym.is_none() => {
                return Err(Fallback::LOGIN_REQUIRED);
            }
            Some(l) => Some(l.user.id),
        }
    } else {
        match require_user(&call).await? {
            Ok(id) => Some(id),
            Err(res) => return Ok(res),
        }
    };
    if let Some(me) = me_opt {
        if let Some(res) = check_limited_access_for_students(&call, me).await? {
            return Ok(res);
        }
    }
    let current_bm = match call.params.get("page") {
        None => None,
        Some(p) => match decode_planner_bookmark(p)? {
            Ok(b) => b,
            Err(e) => {
                // `stale?(etag:)` set the cache headers before `paginate` raised
                let mut res = call.error(e);
                res.headers_mut().insert(
                    axum::http::header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("max-age=0, private, must-revalidate"),
                );
                return Ok(res);
            }
        },
    };
    let tz = resolve_planner_tz(&call, me_opt).await?;

    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let includes = ruby_array(&call.params, "include");
    let include_concluded = includes.iter().any(|s| s == "concluded");
    let include_all_courses = includes.iter().any(|s| s == "all_courses");
    let include_account_calendars = includes.iter().any(|s| s == "account_calendars");
    let mut raw_context_codes = ruby_array(&call.params, "context_codes");
    let has_context_codes = !raw_context_codes.is_empty();
    let has_observed_user = call.params.get("observed_user_id").is_some();

    // set_user (app/controllers/planner_controller.rb:180-203)
    // Runs before both the public_access (filter=all_ungraded_todo_items) and normal paths.
    let target_user_opt: Option<i64> = if let Some(ref uid_str) = path_user_id {
        let me = me_opt.ok_or(Fallback::LOGIN_REQUIRED)?;
        let Some(uid) = crate::api::find::user_id(pool, call.ctx.domain_root_account.id, Some(me), uid_str).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if db::user_prefs(pool, uid).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        if uid != me {
            let scope = GroupScope {
                users: vec![UserId(me), UserId(uid)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let ok = perm
                .ask(|p| p.grants(&p.facts.users[&UserId(uid)], Some(UserId(me)), "read_as_parent"))
                .await?;
            if !ok {
                return Ok(unauthorized(&call));
            }
        }
        Some(uid)
    } else if let Some(obs_str) = call.params.get("observed_user_id") {
        if !has_context_codes && !include_all_courses {
            return Ok(unauthorized(&call));
        }
        let obs_id = super::api_find_user(&call, obs_str).await?;
        if db::user_prefs(pool, obs_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        if !include_all_courses {
            // The public filter skips require_user, but get_contexts
            // still calls observer_enrollments on @current_user.
            let me = me_opt.ok_or_else(|| Fallback::no_method_on(
                "observer_enrollments", &crate::api::Param::Null,
            ))?;
            // `where(associated_user_id: params[:observed_user_id])` casts the raw param
            let valid_course_ids: HashSet<i64> = match crate::api::find::where_id(obs_str) {
                Some(obs) => db::observer_course_ids(pool, me, obs).await?.into_iter().collect(),
                None => HashSet::new(),
            };
            let mut narrowed = Vec::with_capacity(raw_context_codes.len());
            // `type, id = code.split("_", 2)`, kept when `valid_course_ids.include?(id.to_i)`
            for code in raw_context_codes {
                if let Some(rest) = code.strip_prefix("course_")
                    && valid_course_ids.contains(&crate::api::paginate::ruby_to_i(rest))
                {
                    narrowed.push(code);
                }
            }
            raw_context_codes = narrowed;
            if raw_context_codes.is_empty() {
                return Ok(unauthorized(&call));
            }
        }
        Some(obs_id)
    } else {
        me_opt
    };

    // set_date_range (in request timezone!)
    let now = call.ctx.clock.now_naive();
    let today = tz.today(now);
    let today_start = tz.beginning_of_day_utc(today);
    let raw_start = call.params.get("start_date").filter(|s| !s.trim().is_empty());
    let raw_end = call.params.get("end_date").filter(|s| !s.trim().is_empty());
    let (start_date, end_date) = if raw_start.is_none() && raw_end.is_none() {
        // `PlannerController#set_date_range` passes `2.weeks.ago.beginning_of_day` (a Time, not
        // String) to `formatted_planner_date`, which requires `val.is_a?(String)` and therefore
        // falls back to `10.years.ago/from_now.beginning_of_day`.
        let s_def = tz.beginning_of_day_utc(today - Duration::days(3652));
        let e_def = tz.beginning_of_day_utc(today + Duration::days(3652));
        (s_def, e_def)
    } else {
        let s_far = tz.beginning_of_day_utc(today - Duration::days(3652));
        let e_far = tz.beginning_of_day_utc(today + Duration::days(3652));
        let s = match parse_planner_date_in_tz("start_date", raw_start, Some(s_far), false, &tz) {
            Ok(Some(dt)) => dt,
            Ok(None) => s_far,
            Err(msg) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": msg }),
                )));
            }
        };
        let e = match parse_planner_date_in_tz("end_date", raw_end, Some(e_far), false, &tz) {
            Ok(Some(dt)) => dt,
            Ok(None) => e_far,
            Err(msg) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": msg }),
                )));
            }
        };
        let _ = today_start;
        (s, e)
    };

    let per_page: usize = call
        .params
        .get("per_page")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(10)
        .clamp(1, 100) as usize;
    let descending = call.params.get("order") == Some("desc");

    // `api_v1_user_planner_items_url` reuses the path's `user_id` (`self`)
    let base_url = match (&path_user_id, target_user_opt) {
        (Some(raw), Some(_)) => format!("{}/api/v1/users/{raw}/planner/items", call.origin),
        _ => format!("{}/api/v1/planner/items", call.origin),
    };

    let image_origin = if call.ctx.app.test_mode {
        format!("http://{}", test_host.as_deref().unwrap_or("localhost"))
    } else {
        call.origin.clone()
    };

    // Fast path for `filter=all_ungraded_todo_items` (supports public / teacher / student)
    if public_access {
        if !has_context_codes && include_all_courses {
            let Some(uid) = target_user_opt else { return Ok(unauthorized(&call)) };
            let mut courses = if include_concluded {
                db::all_course_ids(pool, uid).await?
            } else {
                db::participating_student_course_ids(pool, uid).await?
            };
            if has_observed_user {
                let me = me_opt.ok_or_else(|| Fallback::no_method_on(
                    "observer_enrollments", &crate::api::Param::Null,
                ))?;
                let allowed = db::observer_course_ids(pool, me, uid).await?;
                courses.retain(|id| allowed.contains(id));
            }
            raw_context_codes.extend(courses.into_iter().map(|id| format!("course_{id}")));
            let groups = db::group_ids_for_todo_lists(pool, uid).await?;
            raw_context_codes.extend(groups.into_iter().map(|id| format!("group_{id}")));
            raw_context_codes.push(format!("user_{uid}"));
        } else if !has_context_codes {
            // `@contexts` is never set
            return Err(Fallback::nil_method("partition"));
        }
        return planner_all_ungraded_action(
            &call,
            target_user_opt,
            &raw_context_codes,
            start_date,
            end_date,
            per_page,
            descending,
            &base_url,
            current_bm.as_ref(),
            &image_origin,
        )
        .await;
    }

    let me = me_opt.unwrap();
    let target_user = target_user_opt.unwrap();

    // `set_params`: with no context codes (or with `include[]=account_calendars` and no
    // `account_` code) the user's enabled account calendars join the contexts
    let enabled_accounts = if (!has_context_codes || include_account_calendars)
        && db::any_visible_account_calendars(pool).await?
    {
        enabled_account_calendar_ids(pool, target_user).await?
    } else {
        vec![]
    };

    // Resolve valid course_ids, group_ids, user_ids, account_ids
    let student_courses: Vec<i64> = if include_concluded {
        db::all_course_ids(pool, target_user).await?
    } else {
        db::participating_student_course_ids(pool, target_user).await?
    };
    let student_course_set: HashSet<i64> = student_courses.iter().copied().collect();
    let user_groups: Vec<i64> = db::group_ids_for_todo_lists(pool, target_user).await?;
    let user_group_set: HashSet<i64> = user_groups.iter().copied().collect();

    let (course_ids, group_ids, user_ids, account_ids) = if has_context_codes {
        let mut req_courses = Vec::new();
        let mut req_groups = Vec::new();
        let mut req_users = Vec::new();
        let mut req_accounts = Vec::new();
        // `parse_asset_string_list`: an empty id matches no row
        for code in &raw_context_codes {
            let (class, id) = super::parse_asset_string(code);
            let Some(id) = id else { continue };
            if !matches!(class.as_str(), "Course" | "Group" | "User" | "Account") {
                continue;
            }
            let id = super::asset_id(id)?;
            match class.as_str() {
                "Course" => req_courses.push(id),
                "Group" => req_groups.push(id),
                "User" => req_users.push(id),
                "Account" => req_accounts.push(id),
                _ => {}
            }
        }
        let allowed_acct_set: HashSet<i64> = if req_accounts.is_empty() {
            HashSet::new()
        } else {
            db::user_allowed_account_calendar_ids(pool, target_user)
                .await?
                .into_iter()
                .collect()
        };
        let mut valid_courses: Vec<i64> = req_courses
            .iter()
            .copied()
            .filter(|c| student_course_set.contains(c))
            .collect();
        let missing_courses: Vec<i64> = req_courses
            .iter()
            .copied()
            .filter(|c| !student_course_set.contains(c))
            .collect();
        let mut valid_groups: Vec<i64> = req_groups
            .iter()
            .copied()
            .filter(|g| user_group_set.contains(g))
            .collect();
        let missing_groups: Vec<i64> = req_groups
            .iter()
            .copied()
            .filter(|g| !user_group_set.contains(g))
            .collect();
        let mut valid_users: Vec<i64> = req_users.iter().copied().filter(|&u| u == target_user).collect();
        let missing_users: Vec<i64> = req_users.iter().copied().filter(|&u| u != target_user).collect();
        let mut valid_accounts: Vec<i64> = req_accounts
            .iter()
            .copied()
            .filter(|a| allowed_acct_set.contains(a))
            .collect();
        if include_account_calendars && req_accounts.is_empty() {
            valid_accounts = enabled_accounts.clone();
        }
        let missing_accounts: Vec<i64> = req_accounts
            .iter()
            .copied()
            .filter(|a| !allowed_acct_set.contains(a))
            .collect();

        if !missing_courses.is_empty()
            || !missing_groups.is_empty()
            || !missing_users.is_empty()
            || !missing_accounts.is_empty()
        {
            let (ex_c, ex_g, ex_u, ex_a) = db::existing_context_ids_for_planner(
                pool,
                &missing_courses,
                &missing_groups,
                &missing_users,
                &missing_accounts,
            )
            .await?;
            if !ex_c.is_empty() || !ex_g.is_empty() || !ex_u.is_empty() || !ex_a.is_empty() {
                let mut scope_users = vec![UserId(target_user)];
                for &u in &ex_u {
                    if u != target_user {
                        scope_users.push(UserId(u));
                    }
                }
                let scope = GroupScope {
                    users: scope_users,
                    courses: ex_c.iter().copied().map(CourseId).collect(),
                    groups: ex_g.clone(),
                    accounts: ex_a.iter().copied().map(AccountId).collect(),
                    ..GroupScope::default()
                };
                let mut perm = Perm::load(&call, &scope).await?;
                let ok = perm
                    .ask(|p| {
                        let u = Some(UserId(target_user));
                        let c_ok = ex_c.iter().all(|&cid| {
                            p.facts
                                .courses
                                .get(&CourseId(cid))
                                .is_some_and(|c| p.grants(c, u, "read"))
                        });
                        let g_ok = ex_g.iter().all(|&gid| {
                            p.facts
                                .group_facts
                                .groups
                                .get(&gid)
                                .is_some_and(|g| p.grants(g, u, "read"))
                        });
                        let u_ok = ex_u.iter().all(|&uid| {
                            p.facts
                                .users
                                .get(&UserId(uid))
                                .is_some_and(|usr| p.grants(usr, u, "read"))
                        });
                        let a_ok = ex_a.iter().all(|&aid| {
                            p.facts
                                .accounts
                                .get(&AccountId(aid))
                                .is_some_and(|a| p.grants(a, u, "read"))
                        });
                        c_ok && g_ok && u_ok && a_ok
                    })
                    .await?;
                if !ok {
                    return Ok(super::json_unauthorized(&call));
                }
                if !has_observed_user {
                    valid_courses.extend(ex_c);
                }
                valid_groups.extend(ex_g);
                valid_users.extend(ex_u);
                valid_accounts.extend(ex_a);
            }
        }
        (valid_courses, valid_groups, valid_users, valid_accounts)
    } else if include_all_courses && target_user != me {
        let obs_cids: HashSet<i64> = db::observer_course_ids(pool, me, target_user)
            .await?
            .into_iter()
            .collect();
        let cids: Vec<i64> = student_courses
            .into_iter()
            .filter(|c| obs_cids.contains(c))
            .collect();
        let accts = if include_account_calendars { enabled_accounts.clone() } else { vec![] };
        (cids, user_groups, vec![target_user], accts)
    } else if include_all_courses {
        let accts = if include_account_calendars { enabled_accounts.clone() } else { vec![] };
        (student_courses, user_groups, vec![target_user], accts)
    } else {
        (student_courses, user_groups, vec![target_user], enabled_accounts.clone())
    };

    // objects_needing intersects requested contexts with the student's
    // enrollments and memberships even after the controller's read check.
    // Events and planner notes use the full set of readable contexts.
    let todo_courses: Vec<_> = course_ids.iter().copied().filter(|id| student_course_set.contains(id)).collect();
    let todo_groups: Vec<_> = group_ids.iter().copied().filter(|id| user_group_set.contains(id)).collect();
    let mut context_codes: Vec<String> = course_ids.iter().map(|c| format!("course_{c}")).collect();
    context_codes.extend(group_ids.iter().map(|g| format!("group_{g}")));
    context_codes.extend(user_ids.iter().map(|u| format!("user_{u}")));
    context_codes.extend(account_ids.iter().map(|a| format!("account_{a}")));

    let is_new_activity = filter.as_deref() == Some("new_activity");
    let ungraded_only = filter.as_deref() == Some("ungraded_todo_items");

    // Check `planner_submittable_completion_filter` feature flag on site_admin if filtering by completion
    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };

    let mut pr_rows: Vec<db::PlannerPeerReviewRow> = Vec::new();
    let (
        mut asg_rows,
        quiz_rows,
        cal_rows,
        page_rows,
        disc_rows,
        note_rows,
        mut sub_asg_rows,
    ): (
        Vec<PlannerAssignmentRow>,
        Vec<PlannerUngradedQuizRow>,
        Vec<CalendarEventRow>,
        Vec<PlannerWikiPageRow>,
        Vec<PlannerDiscussionRow>,
        Vec<PlannerNoteRow>,
        Vec<PlannerSubAssignmentRow>,
    ) = if is_new_activity {
        let ud = db::planner_unread_discussions(
            pool,
            target_user,
            &todo_courses,
            &todo_groups,
            start_date,
            end_date,
        )
        .await?;
        let ua = db::planner_unread_assignments(
            pool,
            target_user,
            &todo_courses,
            start_date,
            end_date,
        )
        .await?;
        let usa = db::planner_unread_sub_assignments(
            pool,
            target_user,
            &todo_courses,
            start_date,
            end_date,
        )
        .await?;
        (ua, vec![], vec![], vec![], ud, vec![], usa)
    } else {
        // Check unported item types (`assessment_requests` peer reviews)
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


        // Determine courses with discussion_checkpoints and peer_review_allocation_and_grading enabled
        let cinfo_rows = db::course_basic_info(pool, &course_ids).await?;
        let mut cp_courses: Vec<i64> = Vec::new();
        let mut praa_courses: Vec<i64> = Vec::new();
        let mut acct_cp_cache: HashMap<i64, bool> = HashMap::new();
        for &(cid, _, _, acct_id, _, _) in &cinfo_rows {
            let on = if let Some(&v) = acct_cp_cache.get(&acct_id) {
                v
            } else {
                let t = Target::account(&flag_env, acct_id).await?;
                let v = flag_env.feature_enabled(&t, "discussion_checkpoints").await?;
                acct_cp_cache.insert(acct_id, v);
                v
            };
            if on {
                cp_courses.push(cid);
            }
            if presence.has_sub_assignments {
                if let Some(ct) = Target::load(
                    &flag_env,
                    canvas_db::feature_flags::ContextRef::Course(cid),
                )
                .await?
                {
                    if flag_env
                        .feature_enabled(&ct, "peer_review_allocation_and_grading")
                        .await?
                    {
                        praa_courses.push(cid);
                    }
                }
            }
        }

        let completion_filter = match filter.as_deref() {
            Some("incomplete_items") => Some("incomplete_items"),
            Some("complete_items") => Some("complete_items"),
            _ => None,
        };

        // `peer_reviews_collection`: `submissions_needing_peer_review` outside
        // peer-review-allocation courses
        if !ungraded_only && presence.has_assessment_requests {
            pr_rows = db::planner_peer_reviews(
                pool,
                target_user,
                &course_ids,
                &praa_courses,
                start_date,
                end_date,
                completion_filter,
            )
            .await?;
        }

        let asgs = if ungraded_only || !presence.has_assignments {
            vec![]
        } else {
            let submittable_filter = if completion_filter.is_some() {
                let sa_t = Target::account(&flag_env, site_admin).await?;
                flag_env
                    .feature_enabled(&sa_t, "planner_submittable_completion_filter")
                    .await?
            } else {
                false
            };
            db::planner_assignments_for_user_ex(
                pool,
                target_user,
                &course_ids,
                &cp_courses,
                start_date,
                end_date,
                completion_filter,
                submittable_filter,
            )
            .await?
        };

        let quizzes = if ungraded_only || !presence.has_quizzes {
            vec![]
        } else {
            db::planner_ungraded_quizzes_for_user(
                pool,
                target_user,
                &todo_courses,
                start_date,
                end_date,
                completion_filter,
            )
            .await?
        };

        let cals = if ungraded_only || !presence.has_calendar_events {
            vec![]
        } else {
            let sec_codes =
                user_section_context_codes(&call, target_user, &context_codes, false, false)
                    .await?;
            db::planner_calendar_events(
                pool,
                target_user,
                &context_codes,
                &sec_codes,
                start_date,
                end_date,
                completion_filter,
            )
            .await?
        };

        let pages = if !presence.has_wiki_pages {
            vec![]
        } else {
            db::planner_wiki_pages(
                pool,
                Some(target_user),
                &todo_courses,
                &[],
                &todo_groups,
                start_date,
                end_date,
                completion_filter,
            )
            .await?
        };

        let discs = if !presence.has_discussion_topics {
            vec![]
        } else {
            db::planner_discussions(
                pool,
                Some(target_user),
                &todo_courses,
                &[],
                &todo_groups,
                start_date,
                end_date,
                completion_filter,
                ungraded_only,
            )
            .await?
        };

        let include_null_course = !user_ids.is_empty();
        let notes = if ungraded_only {
            vec![]
        } else {
            db::planner_notes_for_planner(
                pool,
                target_user,
                &course_ids,
                include_null_course,
                start_date,
                end_date,
                filter.as_deref(),
            )
            .await?
        };

        let mut sub_asgs = if ungraded_only || !presence.has_sub_assignments {
            vec![]
        } else {
            let mut v = db::planner_sub_assignments_for_user(
                pool,
                target_user,
                &cp_courses,
                false,
                start_date,
                end_date,
                completion_filter,
            )
            .await?;
            if !praa_courses.is_empty() {
                v.extend(
                    db::planner_sub_assignments_for_user(
                        pool,
                        target_user,
                        &praa_courses,
                        true,
                        start_date,
                        end_date,
                        completion_filter,
                    )
                    .await?,
                );
            }
            v
        };
        let _ = &mut sub_asgs;
        (asgs, quizzes, cals, pages, discs, notes, sub_asgs)
    };

    // Differentiated assignment visibility filter on assignments and sub-assignments
    let mut ov_aids: Vec<i64> = Vec::new();
    if asg_rows.iter().any(|a| a.only_visible_to_overrides) {
        ov_aids.extend(asg_rows.iter().map(|a| a.id));
    }
    if sub_asg_rows.iter().any(|a| a.only_visible_to_overrides) {
        ov_aids.extend(sub_asg_rows.iter().map(|a| a.id));
    }
    if !ov_aids.is_empty() {
        let need = AssignmentNeed {
            assignments: ov_aids.clone(),
            viewer: Some(target_user),
            ..AssignmentNeed::default()
        };
        let arows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let (gscope, cw_scope) = arows.policy_scopes(Some(target_user), domain_root);
        let mut perm = CwCalPerm::load(&call, &gscope, &cw_scope).await?;
        let enc_key = encryption_key(&call)?.to_string();
        let jwt_key = jwt_encryption_key()?;
        let vis: HashSet<i64> = perm
            .ask(|p| {
                let v = View {
                    p,
                    rows: &arows.base,
                    viewer: Some(target_user),
                    domain_root,
                    origin: &call.origin,
                };
                let av = AssignmentView {
                    view: &v,
                    rows: &arows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                ov_aids
                    .iter()
                    .copied()
                    .filter(|aid| {
                        arows
                            .assignments
                            .get(aid)
                            .is_some_and(|row| av.assignment_visible_to_user(row, Some(target_user)))
                    })
                    .collect()
            })
            .await?;
        if asg_rows.iter().any(|a| a.only_visible_to_overrides) {
            asg_rows.retain(|a| vis.contains(&a.id));
        }
        if sub_asg_rows.iter().any(|a| a.only_visible_to_overrides) {
            sub_asg_rows.retain(|a| vis.contains(&a.id));
        }
    }

    // Build unified sortable entries matching `BookmarkedCollection::MergeProxy`
    enum Entry {
        Asg(PlannerAssignmentRow),
        Quiz(PlannerUngradedQuizRow),
        Cal(CalendarEventRow),
        Page(PlannerWikiPageRow),
        Disc(PlannerDiscussionRow),
        Note(PlannerNoteRow),
        SubAsg(PlannerSubAssignmentRow),
        PeerReview(db::PlannerPeerReviewRow),
    }

    let entry_meta = |e: &Entry| -> (&'static str, usize, Option<NaiveDateTime>, i64) {
        if is_new_activity {
            match e {
                Entry::Disc(d) => (
                    "unread_discussion_topics",
                    0,
                    d.todo_date
                        .or(d.posted_at)
                        .or(d.delayed_post_at)
                        .or(Some(d.created_at)),
                    d.id,
                ),
                Entry::Asg(a) => (
                    "unread_assignment_submissions",
                    1,
                    a.cached_due_date.or(a.due_at).or(a.created_at),
                    a.id,
                ),
                Entry::SubAsg(sa) => (
                    "unread_sub_assignment_submissions",
                    2,
                    sa.cached_due_date.or(sa.due_at).or(sa.created_at),
                    sa.id,
                ),
                _ => ("", 99, None, 0),
            }
        } else if ungraded_only {
            match e {
                Entry::Page(p) => ("pages", 0, p.todo_date.or(Some(p.created_at)), p.id),
                Entry::Disc(d) => (
                    "ungraded_discussions",
                    1,
                    d.todo_date.or(d.posted_at).or(Some(d.created_at)),
                    d.id,
                ),
                _ => ("", 99, None, 0),
            }
        } else {
            match e {
                Entry::Asg(a) => (
                    "viewing",
                    0,
                    a.cached_due_date.or(a.due_at).or(a.created_at),
                    a.id,
                ),
                Entry::Quiz(q) => (
                    "ungraded_quizzes",
                    1,
                    q.user_due_date.or(q.due_at).or(q.created_at),
                    q.id,
                ),
                Entry::Note(n) => ("planner_notes", 2, n.todo_date.or(Some(n.created_at)), n.id),
                Entry::Page(p) => ("pages", 3, p.todo_date.or(Some(p.created_at)), p.id),
                Entry::Disc(d) => (
                    "ungraded_discussions",
                    4,
                    d.todo_date.or(d.posted_at).or(Some(d.created_at)),
                    d.id,
                ),
                Entry::Cal(c) => (
                    "calendar_events",
                    5,
                    c.start_at.or(Some(c.created_at)),
                    c.id,
                ),
                Entry::PeerReview(r) => (
                    "peer_reviews",
                    6,
                    r.peer_reviews_due_at.or(r.assessor_cached_due_date).or(Some(r.created_at)),
                    r.id,
                ),
                Entry::SubAsg(sa) if !sa.is_peer_review => (
                    "sub_assignment_viewing",
                    7,
                    sa.cached_due_date.or(sa.due_at).or(sa.created_at),
                    sa.id,
                ),
                Entry::SubAsg(sa) => (
                    "peer_review_sub_assignment_viewing",
                    8,
                    sa.cached_due_date.or(sa.due_at).or(sa.created_at),
                    sa.id,
                ),
            }
        }
    };

    let labels: &[&str] = if is_new_activity {
        &[
            "unread_discussion_topics",
            "unread_assignment_submissions",
            "unread_sub_assignment_submissions",
        ]
    } else if ungraded_only {
        &["pages", "ungraded_discussions"]
    } else {
        &[
            "viewing",
            "ungraded_quizzes",
            "planner_notes",
            "pages",
            "ungraded_discussions",
            "calendar_events",
            "peer_reviews",
            "sub_assignment_viewing",
            "peer_review_sub_assignment_viewing",
        ]
    };

    let mut entries: Vec<Entry> = Vec::with_capacity(
        asg_rows.len()
            + quiz_rows.len()
            + cal_rows.len()
            + page_rows.len()
            + disc_rows.len()
            + note_rows.len()
            + sub_asg_rows.len(),
    );
    entries.extend(asg_rows.into_iter().map(Entry::Asg));
    entries.extend(quiz_rows.into_iter().map(Entry::Quiz));
    entries.extend(cal_rows.into_iter().map(Entry::Cal));
    entries.extend(page_rows.into_iter().map(Entry::Page));
    entries.extend(disc_rows.into_iter().map(Entry::Disc));
    entries.extend(note_rows.into_iter().map(Entry::Note));
    entries.extend(sub_asg_rows.into_iter().map(Entry::SubAsg));
    entries.extend(pr_rows.into_iter().map(Entry::PeerReview));

    let link_header = planner_page(
        &call, &base_url, &mut entries, labels, entry_meta, current_bm.as_ref(), descending, per_page,
    );

    if entries.is_empty() {
        return Ok(api::with_link(call.json(json!([])), &link_header));
    }
    // `stale?(etag:)` and `Api.paginate` ran before the items serialize
    crate::after_write::note_link(&link_header);
    crate::after_write::note_after_stale();

    // Batch-load planner overrides, submission statuses, discussion topic statuses, and context metadata
    let all_overrides: HashMap<(String, i64), PlannerOverrideRow> =
        db::all_planner_overrides_for_user(pool, target_user)
            .await?
            .into_iter()
            .map(|o| ((o.plannable_type.clone(), o.plannable_id), o))
            .collect();

    let mut asg_ids_in_entries: BTreeSet<i64> = BTreeSet::new();
    let mut sub_quiz_ids: Vec<i64> = Vec::new();
    let mut sub_disc_ids: Vec<i64> = Vec::new();
    let mut sub_page_ids: Vec<i64> = Vec::new();
    for e in &entries {
        match e {
            Entry::Asg(a) => {
                asg_ids_in_entries.insert(a.id);
                if a.submission_types.as_deref() == Some("online_quiz") {
                    if let Some(qid) = a.quiz_id {
                        sub_quiz_ids.push(qid);
                    }
                } else if a.submission_types.as_deref() == Some("discussion_topic") {
                    if let Some(tid) = a.discussion_topic_id {
                        sub_disc_ids.push(tid);
                    }
                } else if a.submission_types.as_deref() == Some("wiki_page") {
                    if let Some(pid) = a.wiki_page_id {
                        sub_page_ids.push(pid);
                    }
                }
            }
            Entry::SubAsg(sa) => {
                asg_ids_in_entries.insert(sa.id);
                if !sa.is_peer_review {
                    if let Some(pid) = sa.parent_assignment_id {
                        asg_ids_in_entries.insert(pid);
                    }
                }
            }
            _ => {}
        }
    }
    let asg_ids_vec: Vec<i64> = asg_ids_in_entries.into_iter().collect();
    let sub_statuses: HashMap<i64, PlannerSubStatusRow> =
        db::planner_submission_statuses(pool, target_user, &asg_ids_vec)
            .await?
            .into_iter()
            .map(|s| (s.assignment_id, s))
            .collect();
    let feedback_sub_ids: Vec<i64> = sub_statuses
        .values()
        .filter(|s| s.has_teacher_comment)
        .map(|s| s.id)
        .collect();
    // Match `Submission#read_state(target_user)`: when no `content_participations`
    // row exists for `(Submission, s.id, target_user)`, a posted submission with
    // a score or teacher comment is unread.
    let candidate_unread_sub_ids: Vec<i64> = sub_statuses
        .values()
        .filter(|s| {
            !s.has_unread_participation
                && s.posted_at.is_some()
                && (s.score.is_some() || s.has_teacher_comment)
        })
        .map(|s| s.id)
        .collect();
    let subs_with_any_participation: HashSet<i64> = if candidate_unread_sub_ids.is_empty() {
        HashSet::new()
    } else {
        canvas_db::submissions_rows::content_participations_for_submissions(
            pool,
            &candidate_unread_sub_ids,
            target_user,
        )
        .await?
        .into_iter()
        .map(|cp| cp.content_id)
        .collect()
    };
    let unread_sub_ids: HashSet<i64> = sub_statuses
        .values()
        .filter(|s| {
            s.has_unread_participation
                || (s.posted_at.is_some()
                    && (s.score.is_some() || s.has_teacher_comment)
                    && !subs_with_any_participation.contains(&s.id))
        })
        .map(|s| s.id)
        .collect();
    let use_html_comment = call
        .params
        .value("use_html_comment")
        .is_some_and(|v| !matches!(v, crate::api::Param::Null | crate::api::Param::Bool(false)));
    let teacher_comments: HashMap<i64, PlannerFeedbackCommentRow> = if feedback_sub_ids.is_empty() {
        HashMap::new()
    } else {
        db::planner_last_teacher_comments(pool, target_user, &feedback_sub_ids)
            .await?
            .into_iter()
            .map(|c| (c.submission_id, c))
            .collect()
    };
    let feedback_authors: HashMap<i64, canvas_db::serializer_rows::User> =
        if teacher_comments.is_empty() {
            HashMap::new()
        } else {
            let aids: Vec<i64> = teacher_comments
                .values()
                .filter_map(|c| c.author_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if aids.is_empty() {
                HashMap::new()
            } else {
                canvas_db::serializer_rows::users(pool, &aids)
                    .await?
                    .into_iter()
                    .map(|u| (u.id, u))
                    .collect()
            }
        };
    let avatar_fallback_url = if teacher_comments.is_empty() {
        String::new()
    } else {
        let cdn = canvas_db::settings::get(pool, "cdn_host")
            .await?
            .filter(|s| !s.trim().is_empty());
        match cdn {
            Some(host) => format!("http://{host}/images/messages/avatar-50.png"),
            None => format!("{image_origin}/images/messages/avatar-50.png"),
        }
    };
    let feedback_avatar_urls: HashMap<i64, String> = if feedback_authors.is_empty() {
        HashMap::new()
    } else {
        let gravatar_ids: Vec<i64> = feedback_authors
            .values()
            .filter(|u| {
                u.avatar_image_url.as_deref().is_none_or(str::is_empty)
                    && u.avatar_image_source.as_deref() == Some("gravatar")
            })
            .map(|u| u.id)
            .collect();
        let email_map: HashMap<i64, String> = if gravatar_ids.is_empty() {
            HashMap::new()
        } else {
            canvas_db::serializer_rows::emails(pool, &gravatar_ids)
                .await?
                .into_iter()
                .collect()
        };
        let mut out = HashMap::with_capacity(feedback_authors.len());
        for (&uid, u) in &feedback_authors {
            let url = if let Some(raw) = u.avatar_image_url.as_deref().filter(|s| !s.is_empty()) {
                if matches!(u.avatar_image_source.as_deref(), Some("attachment" | "external"))
                    && crate::routes::users::profile_api::file_association_access_any_ctx(&call.ctx, uid).await?
                {
                    let located = canvas_serializers::avatar::avatar_location(uid, raw)
                        .unwrap_or_else(|| raw.to_string());
                    canvas_serializers::avatar::avatar_fallback_url(Some(&located), &image_origin)
                } else {
                    raw.to_string()
                }
            } else if u.avatar_image_source.as_deref() == Some("gravatar") {
                canvas_serializers::avatar::gravatar_url(
                    email_map.get(&uid).map(String::as_str),
                    50,
                    None,
                    &image_origin,
                )
            } else {
                avatar_fallback_url.clone()
            };
            out.insert(uid, url);
        }
        out
    };

    let sub_quizzes: HashMap<i64, PlannerQuizRow> = db::planner_submittable_quizzes(pool, &sub_quiz_ids)
        .await?
        .into_iter()
        .map(|q| (q.id, q))
        .collect();
    let sub_discs: HashMap<i64, PlannerSubmittableDiscussionRow> =
        db::planner_submittable_discussions(pool, &sub_disc_ids)
            .await?
            .into_iter()
            .map(|d| (d.id, d))
            .collect();
    let sub_pages: HashMap<i64, PlannerWikiPageRow> =
        db::planner_submittable_wiki_pages(pool, &sub_page_ids)
            .await?
            .into_iter()
            .map(|p| (p.id, p))
            .collect();

    let mut disc_ids_set: BTreeSet<i64> = BTreeSet::new();
    for e in &entries {
        match e {
            Entry::Disc(d) => {
                disc_ids_set.insert(d.id);
            }
            Entry::Asg(a) if a.submission_types.as_deref() == Some("discussion_topic") => {
                if let Some(tid) = a.discussion_topic_id {
                    disc_ids_set.insert(tid);
                }
            }
            Entry::SubAsg(sa) if !sa.is_peer_review => {
                if let Some(tid) = sa.parent_discussion_topic_id {
                    disc_ids_set.insert(tid);
                }
            }
            _ => {}
        }
    }
    let disc_ids_in_entries: Vec<i64> = disc_ids_set.into_iter().collect();
    let topic_statuses: HashMap<i64, (i64, String)> =
        db::planner_topic_statuses(pool, Some(target_user), &disc_ids_in_entries)
            .await?
            .into_iter()
            .map(|(tid, cnt, st)| (tid, (cnt, st)))
            .collect();

    let codes = entries.iter().filter_map(|entry| match entry {
        Entry::Cal(c) => c.effective_context_code.as_deref(),
        _ => None,
    }).collect();
    let first_courses = crate::routes::calendar::events_api::first_effective_courses(pool, codes).await?;

    // Collect referenced courses, groups, users & accounts for context_name / context_image
    let mut ref_cids: BTreeSet<i64> = BTreeSet::new();
    let mut ref_gids: BTreeSet<i64> = BTreeSet::new();
    let mut ref_uids: BTreeSet<i64> = BTreeSet::new();
    let mut ref_aids: BTreeSet<i64> = BTreeSet::new();
    for e in &entries {
        match e {
            Entry::Asg(a) => {
                ref_cids.insert(a.context_id);
            }
            Entry::Quiz(q) => {
                ref_cids.insert(q.context_id);
            }
            Entry::PeerReview(r) => {
                ref_cids.insert(r.course_id);
            }
            Entry::SubAsg(sa) => {
                ref_cids.insert(sa.context_id);
            }
            Entry::Page(p) => {
                if p.context_type == "Course" {
                    ref_cids.insert(p.context_id);
                } else if p.context_type == "Group" {
                    ref_gids.insert(p.context_id);
                }
            }
            Entry::Disc(d) => {
                if d.context_type == "Course" {
                    ref_cids.insert(d.context_id);
                } else if d.context_type == "Group" {
                    ref_gids.insert(d.context_id);
                }
            }
            Entry::Note(n) => {
                if let Some(cid) = n.course_id {
                    ref_cids.insert(cid);
                }
            }
            Entry::Cal(c) => match c.context_type.as_str() {
                "CourseSection" => {
                    if let Some(Ok(Some(ContextRef::Course(id)))) = c.effective_context_code.as_deref().map(ContextRef::parse) {
                        ref_cids.insert(id);
                    }
                }
                "Course" => {
                    ref_cids.insert(c.context_id);
                }
                "Group" => {
                    ref_gids.insert(c.context_id);
                }
                "User" => {
                    ref_uids.insert(c.context_id);
                }
                "Account" => {
                    ref_aids.insert(c.context_id);
                }
                _ => {}
            },
        }
    }

    let cids_vec: Vec<i64> = ref_cids.into_iter().collect();
    let gids_vec: Vec<i64> = ref_gids.into_iter().collect();
    let uids_vec: Vec<i64> = ref_uids.into_iter().collect();
    let aids_vec: Vec<i64> = ref_aids.into_iter().collect();
    let cinfo_raw = db::course_basic_info(pool, &cids_vec).await?;
    let mut cinfo_map: HashMap<i64, (Option<String>, Option<String>)> = HashMap::new();
    let mut rqd_candidates: Vec<(i64, i64, i64)> = Vec::new();
    for (id, name, settings, account_id, root_account_id, _) in cinfo_raw {
        let s = canvas_policy::facts::Settings::parse(settings.as_deref());
        if s.truthy("restrict_quantitative_data") {
            rqd_candidates.push((id, account_id, root_account_id));
        }
        cinfo_map.insert(id, (name, settings));
    }
    let gnames: HashMap<i64, Option<String>> = db::group_names(pool, &gids_vec).await?.into_iter().collect();
    let unames: HashMap<i64, Option<String>> = db::user_names(pool, &uids_vec).await?.into_iter().collect();
    let anames: HashMap<i64, Option<String>> = db::account_names(pool, &aids_vec).await?.into_iter().collect();

    // Course#restrict_quantitative_data?(@current_user):
    // root_account.feature_enabled?(:restrict_quantitative_data) && course.restrict_quantitative_data
    // && !account.grants_right?(@current_user, :manage)
    let mut rqd_courses: HashSet<i64> = HashSet::new();
    if !rqd_candidates.is_empty() {
        let mut rqd_flag_cache: HashMap<i64, bool> = HashMap::new();
        let mut flagged_candidates: Vec<(i64, i64)> = Vec::new();
        for (cid, aid, raid) in rqd_candidates {
            let enabled = if let Some(&v) = rqd_flag_cache.get(&raid) {
                v
            } else {
                let t = Target::account(&flag_env, raid).await?;
                let v = flag_env.feature_enabled(&t, "restrict_quantitative_data").await?;
                rqd_flag_cache.insert(raid, v);
                v
            };
            if enabled {
                flagged_candidates.push((cid, aid));
            }
        }
        if !flagged_candidates.is_empty() {
            let mut acct_ids: Vec<AccountId> = flagged_candidates
                .iter()
                .map(|&(_, aid)| AccountId(aid))
                .collect();
            acct_ids.push(AccountId(site_admin));
            acct_ids.push(AccountId(call.ctx.domain_root_account.id));
            acct_ids.sort_by_key(|a| a.0);
            acct_ids.dedup();
            let scope = GroupScope {
                users: vec![UserId(me)],
                accounts: acct_ids,
                ..GroupScope::default()
            };
            let rqd_facts = canvas_policy::enrollment_facts::load_groups(pool, &scope).await?;
            let mut rqd_flags = PolicyFlags::new(&call.ctx.app.flags);
            let managed_accts: HashSet<i64> = rqd_flags
                .settle(&flag_env, |features| {
                    let p = Policy::new(&rqd_facts, features, now);
                    let mut out = HashSet::new();
                    for &(_, aid) in &flagged_candidates {
                        if let Some(pa) = p.facts.accounts.get(&AccountId(aid)) {
                            if p.grants(pa, Some(UserId(me)), "manage") {
                                out.insert(aid);
                            }
                        }
                    }
                    out
                })
                .await?;
            for (cid, aid) in flagged_candidates {
                if !managed_accts.contains(&aid) {
                    rqd_courses.insert(cid);
                }
            }
        }
    }

    let mut course_images: HashMap<i64, Option<String>> = HashMap::new();
    for (&cid, (_, csettings)) in &cinfo_map {
        let settings = canvas_policy::facts::Settings::parse(csettings.as_deref());
        let img = resolve_course_image(pool, cid, &settings, &image_origin).await?;
        course_images.insert(cid, img);
    }

    let user_row = db::user_prefs(pool, target_user).await?.ok_or(Fallback::NOT_FOUND)?;
    let prefs = decode_prefs_hash(user_row.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, target_user, &prefs).await?;

    let hidden = hidden_horizon_courses(&call, &cids_vec, Some(target_user)).await?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in &entries {
        let course = match entry {
            Entry::Asg(a) => Some(a.context_id),
            Entry::SubAsg(a) => Some(a.context_id),
            Entry::Quiz(q) => Some(q.context_id),
            Entry::Page(p) if p.context_type == "Course" => Some(p.context_id),
            Entry::Disc(d) if d.context_type == "Course" => Some(d.context_id),
            Entry::Cal(c) if c.context_type == "Course" => Some(c.context_id),
            _ => None,
        };
        if course.is_some_and(|id| hidden.contains(&id)) {
            continue;
        }
        let obj = match entry {
            Entry::PeerReview(r) => {
                // `student_peer_review_url`: the assignment page while the reviewer hasn't
                // submitted or the course uses the new student view, else
                // `Submission::ShowPresenter#submission_data_url`
                let a2 = r.assessor_workflow_state == "unsubmitted"
                    || match Target::load(&flag_env, canvas_db::feature_flags::ContextRef::Course(r.course_id)).await? {
                        Some(t) => flag_env.feature_enabled(&t, "assignments_2_student").await?,
                        None => false,
                    };
                let html_url = if r.anonymous_peer_reviews == Some(true) {
                    match (r.asset_anonymous_id.as_deref(), a2) {
                        (Some(id), _) => peer_review_path(r.course_id, r.assignment_id, r.user_id, a2, Some(id)),
                        // `anonymous_asset_id: nil` drops out of the query
                        (None, true) => format!("/courses/{}/assignments/{}", r.course_id, r.assignment_id),
                        // `context_assignment_anonymous_submission_url` with a nil id
                        (None, false) => {
                            return Err(Fallback::raised(
                                "ActionController::UrlGenerationError",
                                format!(
                                    "No route matches {{action: \"show\", anonymous_id: nil, assignment_id: {}, controller: \"anonymous_submissions\", course_id: {}}}, possible unmatched constraints: [:anonymous_id]",
                                    r.assignment_id, r.course_id
                                ),
                            ));
                        }
                    }
                } else {
                    peer_review_path(r.course_id, r.assignment_id, r.user_id, a2, None)
                };
                let date = r.peer_reviews_due_at.or(r.assessor_cached_due_date);
                let mut item = Map::new();
                item.insert("context_type".into(), json!("Course"));
                item.insert("course_id".into(), json!(r.course_id));
                item.insert("plannable_id".into(), json!(r.id));
                let ov_val = all_overrides
                    .get(&("AssessmentRequest".into(), r.id))
                    .map(|ov| planner_override_json(ov, Some("AssessmentRequest"), None))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                item.insert("plannable_type".into(), json!("assessment_request"));
                item.insert("new_activity".into(), json!(false));
                item.insert("submissions".into(), json!(false));
                item.insert("plannable_date".into(), opt_time(date));
                let mut plannable = Map::new();
                plannable.insert("id".into(), json!(r.id));
                plannable.insert("title".into(), json!(r.assignment_title));
                plannable.insert("todo_date".into(), opt_time(date));
                plannable.insert("created_at".into(), json!(fmt_time(r.created_at)));
                plannable.insert("updated_at".into(), json!(fmt_time(r.updated_at)));
                plannable.insert("workflow_state".into(), json!(r.workflow_state));
                item.insert("plannable".into(), Value::Object(plannable));
                item.insert("html_url".into(), json!(html_url));
                if let Some((cname, _)) = cinfo_map.get(&r.course_id) {
                    let display_name = nicks.get(&r.course_id).cloned().or_else(|| cname.clone());
                    item.insert("context_name".into(), json!(display_name));
                    item.insert(
                        "context_image".into(),
                        json!(course_images.get(&r.course_id).cloned().flatten()),
                    );
                }
                Value::Object(item)
            }
            Entry::Note(n) => {
                // the items preload `linked_object`, which constantizes its type
                if let (Some(ltype), Some(_)) = (n.linked_object_type.as_deref(), n.linked_object_id)
                    && linked_object_api_type(ltype).is_none()
                {
                    check_linked_class(ltype, true)?;
                }
                let mut item = Map::new();
                item.insert("plannable_id".into(), json!(n.id));
                let ov_val = all_overrides
                    .get(&("PlannerNote".into(), n.id))
                    .map(|ov| planner_override_json(ov, Some("PlannerNote"), None))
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
                    if let Some((cname, _)) = cinfo_map.get(&cid) {
                        let display_name = nicks.get(&cid).cloned().or_else(|| cname.clone());
                        item.insert("context_name".into(), json!(display_name));
                        item.insert("context_image".into(), json!(course_images.get(&cid).cloned().flatten()));
                    }
                }
                Value::Object(item)
            }
            Entry::Asg(a) => {
                let sub_opt = sub_statuses.get(&a.id);
                let (subs_json, sub_new_act, has_feedback_url) = build_planner_sub_status(
                    a,
                    sub_opt,
                    &unread_sub_ids,
                    &teacher_comments,
                    &feedback_avatar_urls,
                    use_html_comment,
                    now,
                );
                let quiz_opt = if a.submission_types.as_deref() == Some("online_quiz") {
                    a.quiz_id.and_then(|qid| sub_quizzes.get(&qid))
                } else {
                    None
                };
                let disc_opt = if a.submission_types.as_deref() == Some("discussion_topic") {
                    a.discussion_topic_id.and_then(|tid| sub_discs.get(&tid))
                } else {
                    None
                };
                let page_opt = if a.submission_types.as_deref() == Some("wiki_page") {
                    a.wiki_page_id.and_then(|pid| sub_pages.get(&pid))
                } else {
                    None
                };

                // `Plannable#planner_override_for(user)` checks submittable_object first, then Assignment
                let ov_opt = if let Some(q) = quiz_opt {
                    all_overrides
                        .get(&("Quizzes::Quiz".into(), q.id))
                        .or_else(|| all_overrides.get(&("Assignment".into(), a.id)))
                } else if let Some(d) = disc_opt {
                    let is_ann = d.kind.as_deref() == Some("Announcement");
                    let cls = if is_ann { "Announcement" } else { "DiscussionTopic" };
                    all_overrides
                        .get(&(cls.into(), d.id))
                        .or_else(|| all_overrides.get(&("DiscussionTopic".into(), d.id)))
                        .or_else(|| all_overrides.get(&("Assignment".into(), a.id)))
                } else if let Some(p) = page_opt {
                    all_overrides
                        .get(&("WikiPage".into(), p.id))
                        .or_else(|| all_overrides.get(&("Assignment".into(), a.id)))
                } else {
                    all_overrides.get(&("Assignment".into(), a.id))
                };
                let ov_val = ov_opt
                    .map(|ov| {
                        let assoc_aid = if ov.plannable_type == "Assignment" {
                            Some(a.id)
                        } else {
                            None
                        };
                        planner_override_json(ov, Some("Assignment"), assoc_aid)
                    })
                    .unwrap_or(Value::Null);

                let mut item = Map::new();
                item.insert("context_type".into(), json!("Course"));
                item.insert("course_id".into(), json!(a.context_id));

                if let Some(q) = quiz_opt {
                    item.insert("plannable_id".into(), json!(q.id));
                    item.insert("planner_override".into(), ov_val);
                    item.insert("plannable_type".into(), json!("quiz"));
                    item.insert("new_activity".into(), json!(sub_new_act));
                    item.insert("submissions".into(), subs_json);
                    item.insert("plannable_date".into(), opt_time(a.cached_due_date.or(a.due_at)));

                    let mut plannable = Map::new();
                    plannable.insert("id".into(), json!(q.id));
                    plannable.insert("title".into(), json!(q.title));
                    plannable.insert("created_at".into(), opt_time(q.created_at));
                    plannable.insert("updated_at".into(), opt_time(q.updated_at));
                    plannable.insert("assignment_id".into(), json!(q.assignment_id));
                    plannable.insert("points_possible".into(), json!(q.points_possible));
                    plannable.insert("due_at".into(), opt_time(q.due_at));
                    item.insert("plannable".into(), Value::Object(plannable));
                    item.insert(
                        "html_url".into(),
                        json!(format!("/courses/{}/quizzes/{}", q.context_id, q.id)),
                    );
                } else if let Some(p) = page_opt {
                    // Notice `lib/api/v1/planner_item.rb:94-100`: `plannable_id` stays `a.id`!
                    item.insert("plannable_id".into(), json!(a.id));
                    item.insert("planner_override".into(), ov_val);
                    item.insert("plannable_type".into(), json!("wiki_page"));
                    item.insert("new_activity".into(), json!(sub_new_act));
                    item.insert("submissions".into(), subs_json);
                    item.insert("plannable_date".into(), opt_time(p.todo_date.or(Some(p.created_at))));

                    let mut plannable = Map::new();
                    plannable.insert("id".into(), json!(p.id));
                    plannable.insert("title".into(), json!(p.title));
                    plannable.insert("todo_date".into(), opt_time(p.todo_date));
                    plannable.insert("url".into(), json!(p.url));
                    plannable.insert("created_at".into(), json!(fmt_time(p.created_at)));
                    plannable.insert("updated_at".into(), json!(fmt_time(p.updated_at)));
                    item.insert("plannable".into(), Value::Object(plannable));

                    let slug = p.url.as_deref().unwrap_or("");
                    item.insert(
                        "html_url".into(),
                        json!(format!("/courses/{}/pages/{slug}", p.context_id)),
                    );
                } else if let Some(d) = disc_opt {
                    let (unread_count, read_state) = match topic_statuses.get(&d.id) {
                        Some((c, s)) => (*c, s.as_str()),
                        None => (0, "unread"),
                    };
                    let new_act = sub_new_act || read_state == "unread" || unread_count > 0;
                    let is_ann = d.kind.as_deref() == Some("Announcement");
                    item.insert("plannable_id".into(), json!(d.id));
                    item.insert("planner_override".into(), ov_val);
                    item.insert(
                        "plannable_type".into(),
                        json!(if is_ann { "announcement" } else { "discussion_topic" }),
                    );
                    item.insert("new_activity".into(), json!(new_act));
                    item.insert("submissions".into(), subs_json);
                    item.insert(
                        "plannable_date".into(),
                        opt_time(a.cached_due_date.or(d.todo_date).or(d.posted_at).or(Some(d.created_at))),
                    );

                    let mut plannable = Map::new();
                    plannable.insert("id".into(), json!(d.id));
                    plannable.insert("title".into(), json!(d.title));
                    plannable.insert("todo_date".into(), opt_time(d.todo_date));
                    plannable.insert("unread_count".into(), json!(unread_count));
                    plannable.insert("read_state".into(), json!(read_state));
                    plannable.insert("created_at".into(), json!(fmt_time(d.created_at)));
                    plannable.insert("updated_at".into(), json!(fmt_time(d.updated_at)));
                    plannable.insert("assignment_id".into(), json!(d.assignment_id));
                    plannable.insert("points_possible".into(), json!(a.points_possible));
                    plannable.insert("due_at".into(), opt_time(a.due_at));
                    item.insert("plannable".into(), Value::Object(plannable));

                    let html_url = if has_feedback_url {
                        format!(
                            "/courses/{}/assignments/{}/submissions/{target_user}",
                            a.context_id, a.id
                        )
                    } else {
                        format!("/courses/{}/discussion_topics/{}", d.context_id, d.id)
                    };
                    item.insert("html_url".into(), json!(html_url));
                } else {
                    item.insert("plannable_id".into(), json!(a.id));
                    item.insert("planner_override".into(), ov_val);
                    item.insert("plannable_type".into(), json!("assignment"));
                    item.insert("new_activity".into(), json!(sub_new_act));
                    item.insert("submissions".into(), subs_json);
                    item.insert("plannable_date".into(), opt_time(a.cached_due_date.or(a.due_at)));

                    let mut plannable = Map::new();
                    plannable.insert("id".into(), json!(a.id));
                    plannable.insert("title".into(), json!(a.title));
                    plannable.insert("created_at".into(), opt_time(a.created_at));
                    plannable.insert("updated_at".into(), opt_time(a.updated_at));
                    plannable.insert("points_possible".into(), json!(a.points_possible));
                    plannable.insert("due_at".into(), opt_time(a.due_at));
                    item.insert("plannable".into(), Value::Object(plannable));

                    let html_url = if has_feedback_url {
                        format!(
                            "/courses/{}/assignments/{}/submissions/{target_user}",
                            a.context_id, a.id
                        )
                    } else {
                        format!("/courses/{}/assignments/{}", a.context_id, a.id)
                    };
                    item.insert("html_url".into(), json!(html_url));
                }
                if rqd_courses.contains(&a.context_id) {
                    if let Some(Value::Object(p)) = item.get_mut("plannable") {
                        p.insert("restrict_quantitative_data".into(), json!(true));
                    }
                }
                if let Some((cname, _)) = cinfo_map.get(&a.context_id) {
                    let display_name = nicks.get(&a.context_id).cloned().or_else(|| cname.clone());
                    item.insert("context_name".into(), json!(display_name));
                    item.insert(
                        "context_image".into(),
                        json!(course_images.get(&a.context_id).cloned().flatten()),
                    );
                }
                Value::Object(item)
            }
            Entry::Quiz(q) => {
                let mut item = Map::new();
                item.insert("context_type".into(), json!("Course"));
                item.insert("course_id".into(), json!(q.context_id));
                item.insert("plannable_id".into(), json!(q.id));
                let ov_val = all_overrides
                    .get(&("Quizzes::Quiz".into(), q.id))
                    .map(|ov| planner_override_json(ov, Some("Quizzes::Quiz"), None))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                item.insert("plannable_type".into(), json!("quiz"));
                item.insert("new_activity".into(), json!(false));
                item.insert("submissions".into(), json!(false));
                item.insert("plannable_date".into(), opt_time(q.user_due_date.or(q.due_at)));

                let mut plannable = Map::new();
                plannable.insert("id".into(), json!(q.id));
                plannable.insert("title".into(), json!(q.title));
                plannable.insert("created_at".into(), opt_time(q.created_at));
                plannable.insert("updated_at".into(), opt_time(q.updated_at));
                plannable.insert("assignment_id".into(), json!(q.assignment_id));
                plannable.insert("points_possible".into(), json!(q.points_possible));
                plannable.insert("due_at".into(), opt_time(q.user_due_date.or(q.due_at)));
                item.insert("plannable".into(), Value::Object(plannable));
                item.insert(
                    "html_url".into(),
                    json!(format!("/courses/{}/quizzes/{}", q.context_id, q.id)),
                );
                if let Some((cname, _)) = cinfo_map.get(&q.context_id) {
                    let display_name = nicks.get(&q.context_id).cloned().or_else(|| cname.clone());
                    item.insert("context_name".into(), json!(display_name));
                    item.insert(
                        "context_image".into(),
                        json!(course_images.get(&q.context_id).cloned().flatten()),
                    );
                }
                Value::Object(item)
            }
            Entry::SubAsg(sa) => {
                let sub_opt = sub_statuses.get(&sa.id);
                let parent_sub_opt = if !sa.is_peer_review {
                    sa.parent_assignment_id.and_then(|pid| sub_statuses.get(&pid))
                } else {
                    sub_opt
                };
                let (subs_json, sub_new_act, has_feedback_url) =
                    build_planner_sub_status_for_sub_asg(
                        sa,
                        sub_opt,
                        parent_sub_opt,
                        &unread_sub_ids,
                        &teacher_comments,
                        &feedback_avatar_urls,
                        use_html_comment,
                        now,
                    );
                let mut item = Map::new();
                item.insert("context_type".into(), json!("Course"));
                item.insert("course_id".into(), json!(sa.context_id));
                item.insert("plannable_id".into(), json!(sa.id));
                let cls = if sa.is_peer_review {
                    "PeerReviewSubAssignment"
                } else {
                    "SubAssignment"
                };
                let ov_val = all_overrides
                    .get(&(cls.into(), sa.id))
                    .map(|ov| planner_override_json(ov, Some(cls), None))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                let api_type = if sa.is_peer_review {
                    "peer_review_sub_assignment"
                } else {
                    "sub_assignment"
                };
                item.insert("plannable_type".into(), json!(api_type));

                if !sa.is_peer_review {
                    if let Some(tid) = sa.parent_discussion_topic_id {
                        let (unread_count, read_state) = match topic_statuses.get(&tid) {
                            Some((c, s)) => (*c, s.as_str()),
                            None => (0, "unread"),
                        };
                        let new_act = sub_new_act || read_state == "unread" || unread_count > 0;
                        item.insert("new_activity".into(), json!(new_act));
                        item.insert("submissions".into(), subs_json);
                        item.insert(
                            "details".into(),
                            json!({
                                "reply_to_entry_required_count": sa.parent_reply_to_entry_required_count.unwrap_or(1)
                            }),
                        );
                        item.insert("plannable_date".into(), opt_time(sa.cached_due_date.or(sa.due_at)));

                        let mut plannable = Map::new();
                        plannable.insert("id".into(), json!(sa.id));
                        plannable.insert("title".into(), json!(sa.title));
                        plannable.insert("unread_count".into(), json!(unread_count));
                        plannable.insert("read_state".into(), json!(read_state));
                        plannable.insert("created_at".into(), opt_time(sa.created_at));
                        plannable.insert("updated_at".into(), opt_time(sa.updated_at));
                        plannable.insert("sub_assignment_tag".into(), json!(sa.sub_assignment_tag));
                        plannable.insert("points_possible".into(), json!(sa.points_possible));
                        plannable.insert("due_at".into(), opt_time(sa.due_at));
                        item.insert("plannable".into(), Value::Object(plannable));

                        let pid = sa.parent_assignment_id.unwrap_or(sa.id);
                        let html_url = if has_feedback_url {
                            format!(
                                "/courses/{}/assignments/{pid}/submissions/{target_user}",
                                sa.context_id
                            )
                        } else {
                            format!("/courses/{}/assignments/{pid}", sa.context_id)
                        };
                        item.insert("html_url".into(), json!(html_url));
                    } else {
                        item.insert("new_activity".into(), json!(false));
                        item.insert("submissions".into(), subs_json);
                        item.insert("plannable_date".into(), opt_time(sa.cached_due_date.or(sa.due_at)));
                        let mut plannable = Map::new();
                        plannable.insert("id".into(), json!(sa.id));
                        plannable.insert("title".into(), json!(sa.title));
                        plannable.insert("created_at".into(), opt_time(sa.created_at));
                        plannable.insert("updated_at".into(), opt_time(sa.updated_at));
                        plannable.insert("points_possible".into(), json!(sa.points_possible));
                        plannable.insert("due_at".into(), opt_time(sa.due_at));
                        item.insert("plannable".into(), Value::Object(plannable));
                        let html_url = if has_feedback_url {
                            format!(
                                "/courses/{}/assignments/{}/submissions/{target_user}",
                                sa.context_id, sa.id
                            )
                        } else {
                            format!("/courses/{}/assignments/{}", sa.context_id, sa.id)
                        };
                        item.insert("html_url".into(), json!(html_url));
                    }
                } else {
                    item.insert("new_activity".into(), json!(sub_new_act));
                    item.insert("submissions".into(), subs_json);
                    item.insert("plannable_date".into(), opt_time(sa.cached_due_date.or(sa.due_at)));
                    let mut plannable = Map::new();
                    plannable.insert("id".into(), json!(sa.id));
                    plannable.insert("title".into(), json!(sa.title));
                    plannable.insert("created_at".into(), opt_time(sa.created_at));
                    plannable.insert("updated_at".into(), opt_time(sa.updated_at));
                    plannable.insert("points_possible".into(), json!(sa.points_possible));
                    plannable.insert("due_at".into(), opt_time(sa.due_at));
                    item.insert("plannable".into(), Value::Object(plannable));
                    let pid = sa.parent_assignment_id.unwrap_or(sa.id);
                    item.insert(
                        "html_url".into(),
                        json!(format!("/courses/{}/assignments/{pid}/peer_reviews", sa.context_id)),
                    );
                }
                if rqd_courses.contains(&sa.context_id) {
                    if let Some(Value::Object(p)) = item.get_mut("plannable") {
                        p.insert("restrict_quantitative_data".into(), json!(true));
                    }
                }
                if let Some((cname, _)) = cinfo_map.get(&sa.context_id) {
                    let display_name = nicks.get(&sa.context_id).cloned().or_else(|| cname.clone());
                    item.insert("context_name".into(), json!(display_name));
                    item.insert(
                        "context_image".into(),
                        json!(course_images.get(&sa.context_id).cloned().flatten()),
                    );
                }
                Value::Object(item)
            }
            Entry::Cal(c) => {
                let mut item = Map::new();
                let (ct_camel, ct_id_key, ct_id_val) = if let Some(ecc) = c.effective_context_code.as_deref() {
                    if let Some((prefix, id_s)) = ecc.rsplit_once('_') {
                        if let Ok(parsed_id) = id_s.parse::<i64>() {
                            (to_camel(prefix), format!("{prefix}_id"), parsed_id)
                        } else {
                            (c.context_type.clone(), format!("{}_id", to_snake(&c.context_type)), c.context_id)
                        }
                    } else {
                        (c.context_type.clone(), format!("{}_id", to_snake(&c.context_type)), c.context_id)
                    }
                } else {
                    (c.context_type.clone(), format!("{}_id", to_snake(&c.context_type)), c.context_id)
                };
                item.insert("context_type".into(), json!(ct_camel));
                item.insert(ct_id_key, json!(ct_id_val));
                item.insert("plannable_id".into(), json!(c.id));
                let ov_val = all_overrides
                    .get(&("CalendarEvent".into(), c.id))
                    .map(|ov| planner_override_json(ov, Some("CalendarEvent"), None))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                item.insert("plannable_type".into(), json!("calendar_event"));
                item.insert("new_activity".into(), json!(false));
                item.insert("submissions".into(), json!(false));
                item.insert("plannable_date".into(), opt_time(c.start_at.or(Some(c.created_at))));

                let mut plannable = Map::new();
                plannable.insert("id".into(), json!(c.id));
                plannable.insert("title".into(), json!(c.title));
                plannable.insert("location_name".into(), json!(c.location_name));
                plannable.insert("created_at".into(), json!(fmt_time(c.created_at)));
                plannable.insert("updated_at".into(), json!(fmt_time(c.updated_at)));
                plannable.insert("all_day".into(), json!(c.all_day));
                plannable.insert("location_address".into(), json!(c.location_address));
                plannable.insert("description".into(), json!(c.description));
                plannable.insert("start_at".into(), opt_time(c.start_at));
                plannable.insert("end_at".into(), opt_time(c.end_at));
                if let Some(url) = extract_online_meeting_url(c.description.as_deref(), c.location_name.as_deref()) {
                    plannable.insert("online_meeting_url".into(), json!(url));
                }
                item.insert("plannable".into(), Value::Object(plannable));

                let eff_ctx = c
                    .effective_context_code
                    .as_deref()
                    .and_then(|s| {
                        first_courses.get(s).copied().map(ContextRef::Course)
                            .or_else(|| ContextRef::parse(s.split(',').next()?).ok().flatten())
                    })
                    .or_else(|| ContextRef::from_type_id(&c.context_type, c.context_id));
                item.insert("html_url".into(), json!(calendar_url_for(&call.origin, eff_ctx, Some(c.id))));

                match c.context_type.as_str() {
                    // CourseSection delegates nickname_for to Course. Only
                    // a Course itself gets the context_image field.
                    "CourseSection" => {
                        if let Some((cname, _)) = cinfo_map.get(&ct_id_val) {
                            let display_name = nicks.get(&ct_id_val).cloned().or_else(|| cname.clone());
                            item.insert("context_name".into(), json!(display_name));
                        }
                    }
                    "Course" => {
                        if let Some((cname, _)) = cinfo_map.get(&c.context_id) {
                            let display_name = nicks.get(&c.context_id).cloned().or_else(|| cname.clone());
                            item.insert("context_name".into(), json!(display_name));
                            item.insert(
                                "context_image".into(),
                                json!(course_images.get(&c.context_id).cloned().flatten()),
                            );
                        }
                    }
                    "Group" => {
                        if let Some(gn) = gnames.get(&c.context_id) {
                            item.insert("context_name".into(), json!(gn));
                        }
                    }
                    "User" => {
                        if let Some(un) = unames.get(&c.context_id) {
                            item.insert("context_name".into(), json!(un));
                        }
                    }
                    "Account" => {
                        if let Some(an) = anames.get(&c.context_id) {
                            item.insert("context_name".into(), json!(an));
                        }
                    }
                    _ => {}
                }
                Value::Object(item)
            }
            Entry::Page(p) => {
                build_wiki_page_planner_item(
                    p,
                    all_overrides.get(&("WikiPage".into(), p.id)),
                    &cinfo_map,
                    &course_images,
                    &gnames,
                    &nicks,
                )
            }
            Entry::Disc(d) => {
                let is_ann = d.kind.as_deref() == Some("Announcement");
                let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
                let ov = all_overrides
                    .get(&(class_name.into(), d.id))
                    .or_else(|| all_overrides.get(&("DiscussionTopic".into(), d.id)));
                build_discussion_planner_item(
                    d,
                    ov,
                    topic_statuses.get(&d.id),
                    &cinfo_map,
                    &course_images,
                    &gnames,
                    &nicks,
                )
            }
        };
        out.push(obj);
    }

    Ok(api::with_link(call.json(Value::Array(out)), &link_header))
}

#[allow(clippy::too_many_arguments)]
async fn planner_all_ungraded_action(
    call: &Call,
    target_user_opt: Option<i64>,
    raw_context_codes: &[String],
    start_date: NaiveDateTime,
    end_date: NaiveDateTime,
    per_page: usize,
    descending: bool,
    base: &str,
    current: Option<&PlannerBookmark>,
    image_origin: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let mut req_courses = Vec::new();
    let mut req_groups = Vec::new();
    let mut req_accounts = Vec::new();
    let mut req_users = Vec::new();
    let mut req_sections = Vec::new();
    // `Context.find_all_by_asset_string`: `Context::CONTEXT_TYPES`, an empty id matching no row
    for code in raw_context_codes {
        let (class, id) = super::parse_asset_string(code);
        let Some(id) = id else { continue };
        let list = match class.as_str() {
            "Course" => &mut req_courses,
            "Group" => &mut req_groups,
            "Account" => &mut req_accounts,
            "User" => &mut req_users,
            "CourseSection" => &mut req_sections,
            _ => continue,
        };
        list.push(super::asset_id(id)?);
    }
    // a user context other than the viewer must grant `read` or `read_syllabus`
    let check_users: Vec<i64> = req_users.iter().copied().filter(|&u| Some(u) != target_user_opt).collect();
    let (_, _, ex_users, _) = db::existing_context_ids_for_planner(pool, &[], &[], &req_users, &[]).await?;
    let check_users: Vec<i64> = check_users.into_iter().filter(|u| ex_users.contains(u)).collect();
    // Accounts hold no ungraded items; one outside the user's account calendars must
    // still grant `read` or `read_syllabus` (`contexts_to_check_permissions`).
    let allowed_accounts: HashSet<i64> = match target_user_opt {
        Some(uid) if !req_accounts.is_empty() => {
            db::user_allowed_account_calendar_ids(pool, uid).await?.into_iter().collect()
        }
        _ => HashSet::new(),
    };
    let missing_accounts: Vec<i64> =
        req_accounts.iter().copied().filter(|a| !allowed_accounts.contains(a)).collect();
    let (_, _, _, check_accounts) =
        db::existing_context_ids_for_planner(pool, &[], &[], &[], &missing_accounts).await?;
    let (_, ex_groups, _, ex_accounts) =
        db::existing_context_ids_for_planner(pool, &[], &req_groups, &[], &req_accounts).await?;

    let cinfo_vec = db::course_basic_info(pool, &req_courses).await?;
    // no context found: `BookmarkedCollection.merge` with no collections
    let no_contexts = cinfo_vec.is_empty()
        && ex_groups.is_empty()
        && ex_accounts.is_empty()
        && ex_users.is_empty()
        && !db::any_course_section(pool, &req_sections).await?;
    let existing_courses: Vec<i64> = cinfo_vec
        .iter()
        .filter(|(_, _, _, _, _, ws)| ws != "deleted")
        .map(|(id, ..)| *id)
        .collect();
    let scope = GroupScope {
        users: target_user_opt.into_iter().chain(check_users.iter().copied()).map(UserId).collect(),
        courses: existing_courses.iter().copied().map(CourseId).collect(),
        groups: req_groups.clone(),
        accounts: check_accounts.iter().copied().map(AccountId).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let (auth_ok, pub_courses, unpub_courses, unpub_groups) = perm
        .ask(|p| {
            let u = target_user_opt.map(UserId);
            for &uid in &check_users {
                let Some(usr) = p.facts.users.get(&UserId(uid)) else {
                    return (false, vec![], vec![], vec![]);
                };
                if !p.grants(usr, u, "read") && !p.grants(usr, u, "read_syllabus") {
                    return (false, vec![], vec![], vec![]);
                }
            }
            for &cid in &existing_courses {
                let Some(c) = p.facts.courses.get(&CourseId(cid)) else {
                    return (false, vec![], vec![], vec![]);
                };
                if !p.grants(c, u, "read") && !p.grants(c, u, "read_syllabus") {
                    return (false, vec![], vec![], vec![]);
                }
            }
            for &gid in &req_groups {
                let Some(g) = p.facts.group_facts.groups.get(&gid) else {
                    return (false, vec![], vec![], vec![]);
                };
                if !p.grants(g, u, "read") {
                    return (false, vec![], vec![], vec![]);
                }
            }
            for &aid in &check_accounts {
                let Some(a) = p.facts.accounts.get(&AccountId(aid)) else {
                    return (false, vec![], vec![], vec![]);
                };
                if !p.grants(a, u, "read") && !p.grants(a, u, "read_syllabus") {
                    return (false, vec![], vec![], vec![]);
                }
            }
            let mut pub_c = Vec::new();
            let mut unpub_c = Vec::new();
            for &cid in &existing_courses {
                let c = &p.facts.courses[&CourseId(cid)];
                if p.grants(c, u, "view_unpublished_items") {
                    unpub_c.push(cid);
                } else {
                    pub_c.push(cid);
                }
            }
            let groups: Vec<_> = req_groups.iter().filter(|id| {
                p.facts.group_facts.groups.get(*id).is_some_and(|g| p.grants(g, u, "view_unpublished_items"))
            }).copied().collect();
            (true, pub_c, unpub_c, groups)
        })
        .await?;
    if !auth_ok {
        return Ok(super::json_unauthorized(call));
    }
    if no_contexts {
        return Err(Fallback::nil_method("+"));
    }

    let pages = db::planner_wiki_pages(
        pool,
        target_user_opt,
        &pub_courses,
        &unpub_courses,
        &req_groups,
        start_date,
        end_date,
        None,
    )
    .await?;
    let discs = db::planner_discussions(
        pool,
        target_user_opt,
        &pub_courses,
        &unpub_courses,
        &req_groups,
        start_date,
        end_date,
        None,
        true,
    )
    .await?;

    enum UgEntry {
        Page(PlannerWikiPageRow),
        Disc(PlannerDiscussionRow),
    }
    let mut entries: Vec<UgEntry> = Vec::with_capacity(pages.len() + discs.len());
    entries.extend(pages.into_iter().map(UgEntry::Page));
    entries.extend(discs.into_iter().map(UgEntry::Disc));
    // All ungraded items use separate published and unpublished scopes
    // per model. Rails numbers only the scopes that have contexts.
    let split = (!pub_courses.is_empty() || req_groups.iter().any(|g| !unpub_groups.contains(g)))
        && (!unpub_courses.is_empty() || !unpub_groups.is_empty());
    let labels: &[&'static str] = if split {
        &["pages_0", "pages_1", "discussions_0", "discussions_1"]
    } else {
        &["pages_0", "discussions_0"]
    };
    let meta = |e: &UgEntry| {
        let (disc, kind, cid, dt, id) = match e {
            UgEntry::Page(p) => (false, p.context_type.as_str(), p.context_id, p.todo_date.or(Some(p.created_at)), p.id),
            UgEntry::Disc(d) => (true, d.context_type.as_str(), d.context_id, d.todo_date.or(d.posted_at).or(Some(d.created_at)), d.id),
        };
        let unpub = if kind == "Course" { unpub_courses.contains(&cid) } else { unpub_groups.contains(&cid) };
        let index = usize::from(disc) * (1 + usize::from(split)) + usize::from(unpub && split);
        (labels[index], index, dt, id)
    };
    let link = planner_page(call, base, &mut entries, labels, meta, current, descending, per_page);
    if entries.is_empty() {
        return Ok(api::with_link(call.json(json!([])), &link));
    }

    let all_overrides: HashMap<(String, i64), PlannerOverrideRow> = match target_user_opt {
        Some(uid) => db::all_planner_overrides_for_user(pool, uid)
            .await?
            .into_iter()
            .map(|o| ((o.plannable_type.clone(), o.plannable_id), o))
            .collect(),
        None => HashMap::new(),
    };
    let disc_ids: Vec<i64> = entries
        .iter()
        .filter_map(|e| match e {
            UgEntry::Disc(d) => Some(d.id),
            _ => None,
        })
        .collect();
    let topic_statuses: HashMap<i64, (i64, String)> =
        db::planner_topic_statuses(pool, target_user_opt, &disc_ids)
            .await?
            .into_iter()
            .map(|(tid, cnt, st)| (tid, (cnt, st)))
            .collect();

    let cinfo_map: HashMap<i64, (Option<String>, Option<String>)> = cinfo_vec
        .into_iter()
        .map(|(id, name, settings, ..)| (id, (name, settings)))
        .collect();
    let gnames: HashMap<i64, Option<String>> = db::group_names(pool, &req_groups).await?.into_iter().collect();
    let mut course_images: HashMap<i64, Option<String>> = HashMap::new();
    for (&cid, (_, csettings)) in &cinfo_map {
        let settings = canvas_policy::facts::Settings::parse(csettings.as_deref());
        let img = resolve_course_image(pool, cid, &settings, image_origin).await?;
        course_images.insert(cid, img);
    }
    let nicks: HashMap<i64, String> = match target_user_opt {
        Some(uid) => match db::user_prefs(pool, uid).await? {
            Some(urow) => {
                let prefs = decode_prefs_hash(urow.preferences.as_deref())?;
                read_all_nicknames(pool, uid, &prefs).await?
            }
            None => HashMap::new(),
        },
        None => HashMap::new(),
    };

    let hidden = hidden_horizon_courses(call, &req_courses, target_user_opt).await?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in &entries {
        match entry {
            UgEntry::Page(p) if p.context_type == "Course" && hidden.contains(&p.context_id) => continue,
            UgEntry::Disc(d) if d.context_type == "Course" && hidden.contains(&d.context_id) => continue,
            UgEntry::Page(p) => out.push(build_wiki_page_planner_item(
                p,
                all_overrides.get(&("WikiPage".into(), p.id)),
                &cinfo_map,
                &course_images,
                &gnames,
                &nicks,
            )),
            UgEntry::Disc(d) => {
                let is_ann = d.kind.as_deref() == Some("Announcement");
                let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
                let ov = all_overrides
                    .get(&(class_name.into(), d.id))
                    .or_else(|| all_overrides.get(&("DiscussionTopic".into(), d.id)));
                out.push(build_discussion_planner_item(
                    d,
                    ov,
                    topic_statuses.get(&d.id),
                    &cinfo_map,
                    &course_images,
                    &gnames,
                    &nicks,
                ));
            }
        }
    }
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

fn build_wiki_page_planner_item(
    p: &PlannerWikiPageRow,
    ov: Option<&PlannerOverrideRow>,
    cinfo_map: &HashMap<i64, (Option<String>, Option<String>)>,
    course_images: &HashMap<i64, Option<String>>,
    gnames: &HashMap<i64, Option<String>>,
    nicks: &HashMap<i64, String>,
) -> Value {
    let mut item = Map::new();
    let is_course = p.context_type == "Course";
    item.insert("context_type".into(), json!(p.context_type));
    if is_course {
        item.insert("course_id".into(), json!(p.context_id));
    } else {
        item.insert("group_id".into(), json!(p.context_id));
    }
    item.insert("plannable_id".into(), json!(p.id));
    let ov_val = ov
        .map(|o| planner_override_json(o, Some("WikiPage"), None))
        .unwrap_or(Value::Null);
    item.insert("planner_override".into(), ov_val);
    item.insert("plannable_type".into(), json!("wiki_page"));
    item.insert("new_activity".into(), json!(false));
    item.insert("submissions".into(), json!(false));
    item.insert("plannable_date".into(), opt_time(p.todo_date.or(Some(p.created_at))));

    let mut plannable = Map::new();
    plannable.insert("id".into(), json!(p.id));
    plannable.insert("title".into(), json!(p.title));
    plannable.insert("todo_date".into(), opt_time(p.todo_date));
    plannable.insert("url".into(), json!(p.url));
    plannable.insert("created_at".into(), json!(fmt_time(p.created_at)));
    plannable.insert("updated_at".into(), json!(fmt_time(p.updated_at)));
    item.insert("plannable".into(), Value::Object(plannable));

    let url_slug = p.url.as_deref().unwrap_or("");
    let html_url = if is_course {
        format!("/courses/{}/pages/{url_slug}", p.context_id)
    } else {
        format!("/groups/{}/pages/{url_slug}", p.context_id)
    };
    item.insert("html_url".into(), json!(html_url));
    if is_course {
        if let Some((cname, _)) = cinfo_map.get(&p.context_id) {
            let display_name = nicks.get(&p.context_id).cloned().or_else(|| cname.clone());
            item.insert("context_name".into(), json!(display_name));
            item.insert(
                "context_image".into(),
                json!(course_images.get(&p.context_id).cloned().flatten()),
            );
        }
    } else if let Some(gn) = gnames.get(&p.context_id) {
        item.insert("context_name".into(), json!(gn));
    }
    Value::Object(item)
}

fn build_discussion_planner_item(
    d: &PlannerDiscussionRow,
    ov: Option<&PlannerOverrideRow>,
    status: Option<&(i64, String)>,
    cinfo_map: &HashMap<i64, (Option<String>, Option<String>)>,
    course_images: &HashMap<i64, Option<String>>,
    gnames: &HashMap<i64, Option<String>>,
    nicks: &HashMap<i64, String>,
) -> Value {
    let is_ann = d.kind.as_deref() == Some("Announcement");
    let is_course = d.context_type == "Course";
    let (unread_count, read_state) = match status {
        Some((c, s)) => (*c, s.as_str()),
        None => (0, "unread"),
    };
    let marked_complete = ov.is_some_and(|o| o.marked_complete.unwrap_or(false));
    let new_activity = if is_ann && marked_complete {
        false
    } else {
        read_state == "unread" || unread_count > 0
    };

    let mut item = Map::new();
    item.insert("context_type".into(), json!(d.context_type));
    if is_course {
        item.insert("course_id".into(), json!(d.context_id));
    } else {
        item.insert("group_id".into(), json!(d.context_id));
    }
    item.insert("plannable_id".into(), json!(d.id));
    let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
    let ov_val = ov
        .map(|o| planner_override_json(o, Some(class_name), None))
        .unwrap_or(Value::Null);
    item.insert("planner_override".into(), ov_val);
    item.insert(
        "plannable_type".into(),
        json!(if is_ann { "announcement" } else { "discussion_topic" }),
    );
    item.insert("new_activity".into(), json!(new_activity));
    item.insert("submissions".into(), json!(false));

    let plannable_date = if is_ann {
        d.posted_at.or(Some(d.created_at))
    } else {
        d.todo_date.or(d.posted_at).or(Some(d.created_at))
    };
    item.insert("plannable_date".into(), opt_time(plannable_date));

    let mut plannable = Map::new();
    plannable.insert("id".into(), json!(d.id));
    plannable.insert("title".into(), json!(d.title));
    if !is_ann {
        plannable.insert("todo_date".into(), opt_time(d.todo_date));
    }
    plannable.insert("unread_count".into(), json!(unread_count));
    plannable.insert("read_state".into(), json!(read_state));
    plannable.insert("created_at".into(), json!(fmt_time(d.created_at)));
    plannable.insert("updated_at".into(), json!(fmt_time(d.updated_at)));
    if !is_ann {
        plannable.insert("assignment_id".into(), Value::Null);
    }
    item.insert("plannable".into(), Value::Object(plannable));

    let html_url = if is_course {
        format!("/courses/{}/discussion_topics/{}", d.context_id, d.id)
    } else {
        format!("/groups/{}/discussion_topics/{}", d.context_id, d.id)
    };
    item.insert("html_url".into(), json!(html_url));
    if is_course {
        if let Some((cname, _)) = cinfo_map.get(&d.context_id) {
            let display_name = nicks.get(&d.context_id).cloned().or_else(|| cname.clone());
            item.insert("context_name".into(), json!(display_name));
            item.insert(
                "context_image".into(),
                json!(course_images.get(&d.context_id).cloned().flatten()),
            );
        }
    } else if let Some(gn) = gnames.get(&d.context_id) {
        item.insert("context_name".into(), json!(gn));
    }
    Value::Object(item)
}

fn build_feedback_json(
    c: &PlannerFeedbackCommentRow,
    feedback_avatar_urls: &HashMap<i64, String>,
    use_html_comment: bool,
) -> Value {
    let comment_val = if use_html_comment {
        c.comment.clone().map(Value::String).unwrap_or(Value::Null)
    } else {
        Value::String(canvas_a11y::sanitize::html_text(
            c.comment.as_deref().unwrap_or(""),
        ))
    };
    let is_media = c.media_comment_id.as_deref().is_some_and(|s| !s.is_empty());
    let mut m = Map::new();
    m.insert("comment".into(), comment_val);
    m.insert("is_media".into(), Value::Bool(is_media));
    if !c.anonymous.unwrap_or(false) && !c.anonymous_peer_reviews.unwrap_or(false) {
        let author_name = c.author_name.clone().map(Value::String).unwrap_or(Value::Null);
        let author_avatar_url = c
            .author_id
            .and_then(|aid| feedback_avatar_urls.get(&aid))
            .cloned()
            .map(Value::String)
            .unwrap_or(Value::Null);
        m.insert("author_name".into(), author_name);
        m.insert("author_avatar_url".into(), author_avatar_url);
    }
    Value::Object(m)
}

#[allow(clippy::too_many_arguments)]
fn build_planner_sub_status(
    a: &PlannerAssignmentRow,
    sub_opt: Option<&PlannerSubStatusRow>,
    unread_sub_ids: &HashSet<i64>,
    teacher_comments: &HashMap<i64, PlannerFeedbackCommentRow>,
    feedback_avatar_urls: &HashMap<i64, String>,
    use_html_comment: bool,
    now: NaiveDateTime,
) -> (Value, bool, bool) {
    build_planner_sub_status_raw(
        a.muted,
        a.submission_types.as_deref(),
        sub_opt,
        sub_opt,
        unread_sub_ids,
        teacher_comments,
        feedback_avatar_urls,
        use_html_comment,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_planner_sub_status_for_sub_asg(
    sa: &PlannerSubAssignmentRow,
    sub_opt: Option<&PlannerSubStatusRow>,
    parent_sub_opt: Option<&PlannerSubStatusRow>,
    unread_sub_ids: &HashSet<i64>,
    teacher_comments: &HashMap<i64, PlannerFeedbackCommentRow>,
    feedback_avatar_urls: &HashMap<i64, String>,
    use_html_comment: bool,
    now: NaiveDateTime,
) -> (Value, bool, bool) {
    build_planner_sub_status_raw(
        sa.muted,
        sa.submission_types.as_deref(),
        sub_opt,
        parent_sub_opt,
        unread_sub_ids,
        teacher_comments,
        feedback_avatar_urls,
        use_html_comment,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_planner_sub_status_raw(
    muted: bool,
    submission_types: Option<&str>,
    sub_opt: Option<&PlannerSubStatusRow>,
    feedback_sub_opt: Option<&PlannerSubStatusRow>,
    unread_sub_ids: &HashSet<i64>,
    teacher_comments: &HashMap<i64, PlannerFeedbackCommentRow>,
    feedback_avatar_urls: &HashMap<i64, String>,
    use_html_comment: bool,
    now: NaiveDateTime,
) -> (Value, bool, bool) {
    let feedback_comment = feedback_sub_opt.and_then(|fs| teacher_comments.get(&fs.id));
    let has_feedback = feedback_comment.is_some();
    let feedback_val = feedback_comment.map(|c| {
        build_feedback_json(c, feedback_avatar_urls, use_html_comment)
    });
    let Some(s) = sub_opt else {
        let mut m = Map::new();
        m.insert("submitted".into(), Value::Null);
        m.insert("excused".into(), Value::Null);
        m.insert("graded".into(), Value::Null);
        m.insert("posted_at".into(), Value::Null);
        m.insert("late".into(), Value::Null);
        m.insert("missing".into(), Value::Null);
        m.insert("needs_grading".into(), Value::Null);
        m.insert("has_feedback".into(), Value::Bool(has_feedback));
        m.insert("redo_request".into(), Value::Null);
        if let Some(fv) = feedback_val {
            m.insert("feedback".into(), fv);
        }
        let new_activity = feedback_sub_opt.is_some_and(|fs| unread_sub_ids.contains(&fs.id));
        return (Value::Object(m), new_activity, has_feedback);
    };
    let submitted = s.submission_type.is_some();
    let excused = s.excused.unwrap_or(false);
    let graded = s.workflow_state == "graded" && !muted && s.posted_at.is_some();
    let late = if excused || s.custom_grade_status_id.is_some() {
        false
    } else if let Some(lps) = s.late_policy_status.as_deref().filter(|v| !v.is_empty()) {
        lps == "late"
    } else if let Some(sub_at) = s.submitted_at {
        if let Some(ov) = s.seconds_late_override {
            ov > 0
        } else if let Some(due) = s.cached_due_date {
            sub_at > due
        } else {
            false
        }
    } else {
        false
    };
    let missing = compute_submission_missing(submission_types, s, now);
    let needs_grading = submitted
        && (s.workflow_state == "pending_review"
            || (matches!(s.workflow_state.as_str(), "submitted" | "graded")
                && (s.score.is_none() || !s.grade_matches_current_submission.unwrap_or(true))));
    let redo_request = s.redo_request.unwrap_or(false);
    let new_activity = feedback_sub_opt.is_some_and(|fs| unread_sub_ids.contains(&fs.id));
    let has_feedback_url = submitted || graded || has_feedback;

    let mut m = Map::new();
    m.insert("submitted".into(), Value::Bool(submitted));
    m.insert("excused".into(), Value::Bool(excused));
    m.insert("graded".into(), Value::Bool(graded));
    m.insert("posted_at".into(), opt_time(s.posted_at));
    m.insert("late".into(), Value::Bool(late));
    m.insert("missing".into(), Value::Bool(missing));
    m.insert("needs_grading".into(), Value::Bool(needs_grading));
    m.insert("has_feedback".into(), Value::Bool(has_feedback));
    m.insert("redo_request".into(), Value::Bool(redo_request));
    if let Some(fv) = feedback_val {
        m.insert("feedback".into(), fv);
    }
    (Value::Object(m), new_activity, has_feedback_url)
}

fn compute_submission_missing(
    submission_types: Option<&str>,
    s: &PlannerSubStatusRow,
    now: NaiveDateTime,
) -> bool {
    if s.excused.unwrap_or(false) || s.custom_grade_status_id.is_some() {
        return false;
    }
    if s.late_policy_status.as_deref() == Some("extended")
        || s.late_policy_status.as_deref() == Some("none")
    {
        return false;
    }
    if s.late_policy_status.as_deref() == Some("missing") {
        return true;
    }
    if s.submission_type.is_some() {
        return false;
    }
    if s.late_policy_status.is_none() && s.grader_id.is_some() {
        return false;
    }
    let Some(due) = s.cached_due_date else {
        return false;
    };
    let Some(st) = submission_types else {
        return false;
    };
    let non_digital = matches!(
        st,
        "" | "none" | "not_graded" | "on_paper" | "wiki_page" | "external_tool" | "ams"
    );
    if non_digital && !s.cached_quiz_lti.unwrap_or(false) {
        return false;
    }
    let grace = if st == "online_quiz" {
        Duration::minutes(1)
    } else {
        Duration::zero()
    };
    now >= due + grace
}

/// `Api::V1::PlannerItem#online_meeting_url`.
fn extract_online_meeting_url(desc: Option<&str>, loc: Option<&str>) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(https://[\w-]+\.zoom\.us/\d+(\?[\w/\-=%]*)?|https://[\w-]+\.zoom\.us/my/[\w.]+(\?[\w/\-=%]*)?|https://[\w-]+\.zoom\.us/j/\d+(\?[\w/\-=%]*)?|https://teams\.microsoft\.com/l/meetup-join/[\w./\-=%]+(\?[\w/\-=%]*)?|https://teams\.live\.com/meet/\d+(\?[\w/\-=%]*)?|https://[\w-]+\.webex\.com/meet/[\w./\-=%]+(\?[\w/\-=%]*)?|https://[\w-]+\.webex\.com/\w+/j\.php(\?[\w/\-=%]*)?|https://meet\.google\.com/[\w/\-=%]+(\?[\w/\-=%]*)?|https?://.*/conferences/\d+/join)",
        )
        .expect("online_meeting_url regex")
    });
    for text in [desc, loc].into_iter().flatten() {
        if let Some(m) = re.find(text) {
            return Some(m.as_str().to_string());
        }
    }
    None
}

fn to_camel(s: &str) -> String {
    // The prefix before the last underscore can also contain a list
    // of course codes on multi-course scheduler reservations.
    let mut name = String::new();
    for token in s.split('_') {
        let mut chars = token.chars();
        if let Some(first) = chars.next() {
            name.push(first.to_ascii_uppercase());
            name.push_str(chars.as_str());
        }
    }
    name
}

fn to_snake(s: &str) -> &'static str {
    match s {
        "Course" => "course",
        "Group" => "group",
        "User" => "user",
        "Account" => "account",
        "CourseSection" => "course_section",
        _ => "context",
    }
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
    let tz = resolve_planner_tz(&call, Some(me)).await?;
    let pool = call.ctx.app.db.default_pool();

    let raw_codes = ruby_array(&call.params, "context_codes");
    let course_filter = if !raw_codes.is_empty() {
        let mut cids = Vec::new();
        let my_code = format!("user_{me}");
        let mut include_null = false;
        for code in &raw_codes {
            if code == &my_code {
                include_null = true;
            } else if let (class, Some(cid)) = super::parse_asset_string(code)
                && class == "Course"
            {
                cids.push(super::asset_id(cid)?);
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
        // `accessible_courses.any?`: a lone `nil` (the user's own code) is falsy
        let include_null = include_null && !accessible.is_empty();
        Some((accessible, include_null))
    } else {
        None
    };

    let start_at = match parse_planner_date_in_tz("start_date", call.params.get("start_date"), None, false, &tz) {
        Ok(d) => d,
        Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
    };
    let end_at = match parse_planner_date_in_tz("end_date", call.params.get("end_date"), None, true, &tz) {
        Ok(d) => d,
        Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
    };

    let filter_ref = course_filter.as_ref().map(|(v, b)| (v.as_slice(), *b));
    let notes = db::list_planner_notes(pool, me, filter_ref, start_at, end_at).await?;
    let mut out = Vec::with_capacity(notes.len());
    for n in &notes {
        out.push(planner_note_json(n, &call.origin, None)?);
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
    let id = super::find_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(note) = db::find_planner_note(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(planner_note_json(&note, &call.origin, Some(&raw_id))?))
}

/// `render json: note.errors, status: :bad_request` for PlannerNote's
/// `validates :title, :todo_date, presence: true`, in validation order.
fn planner_note_blank_errors(
    call: &Call,
    linked_type: Option<&str>,
    title: &str,
    todo_date: Option<NaiveDateTime>,
) -> Option<Response> {
    let mut errors = Map::new();
    // `belongs_to :linked_object, polymorphic: [...]`'s inclusion check
    if linked_type.is_some_and(|t| linked_object_api_type(t).is_none()) {
        errors.insert(
            "linked_object_type".into(),
            json!([{ "attribute": "linked_object_type", "message": "is not included in the list", "type": "inclusion" }]),
        );
    }
    if title.trim().is_empty() {
        errors.insert("title".into(), json!([{ "attribute": "title", "message": "can't be blank", "type": "blank" }]));
    }
    if todo_date.is_none() {
        errors.insert("todo_date".into(), json!([{ "attribute": "todo_date", "message": "can't be blank", "type": "blank" }]));
    }
    (!errors.is_empty()).then(|| {
        call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": Value::Object(errors) })))
    })
}

pub async fn notes_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, notes_create_action).await
}

/// The course and the linked asset must both be readable. The stored
/// polymorphic type is the base class, including for announcements.
async fn planner_link(
    call: &Call,
    me: i64,
    course: i64,
    class: &'static str,
    id: i64,
) -> Result<Option<(&'static str, String)>, Fallback> {
    use crate::routes::calendar::assignments_cal::CwCalPerm;
    use canvas_policy::coursework_facts::CourseworkScope;
    use canvas_policy::wiki_page::{WikiScope, load_wiki};

    let pool = call.ctx.app.db.default_pool();
    if class == "Quizzes::Quiz" {
        use crate::routes::quizzes::common::{eval_course_perms, eval_quiz_rights, load_course_perm};
        use canvas_db::quizzes_store as qdb;
        let quiz = qdb::find_course_quiz(pool, course, id).await?.ok_or(Fallback::NOT_FOUND)?;
        let row = canvas_db::serializer_rows::courses(pool, &[course]).await?
            .pop().ok_or(Fallback::NOT_FOUND)?;
        let mut perm = load_course_perm(call, course, &[]).await?;
        let cp = eval_course_perms(&mut perm, &row, Some(me)).await?;
        // Course :read was checked above. Quiz :read for that viewer
        // depends on publication or management rights.
        let gp = qdb::course_has_grading_periods(pool, course).await?;
        let rights = eval_quiz_rights(
            pool, &row, &quiz, &cp, Some(me), true, gp, call.ctx.clock.now_naive(),
        ).await?;
        return Ok(rights.read.then(|| (class, quiz.title.unwrap_or_default())));
    }
    let title = db::planner_link_title(pool, class, course, id).await?.ok_or(Fallback::NOT_FOUND)?;
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course)],
        ..Default::default()
    };
    let user = Some(UserId(me));
    if class == "WikiPage" {
        let mut perm = Perm::load(call, &scope).await?;
        perm.facts = load_wiki(pool, &WikiScope {
            users: scope.users,
            courses: scope.courses,
            accounts: vec![AccountId(crate::site_admin::id(&call.ctx).await?), AccountId(call.ctx.domain_root_account.id)],
            wiki_pages: vec![id],
            ..Default::default()
        }).await?;
        let can_read = perm.ask(|p| {
            p.facts.wiki.wiki_pages.get(&id).is_some_and(|page| p.wiki_page_can_read(page, user))
        }).await?;
        return Ok(can_read.then_some((class, title)));
    }
    let mut cw = CourseworkScope::default();
    if class == "Assignment" {
        cw.assignments.push(id);
    } else {
        cw.discussion_topics.push(id);
    }
    let mut perm = CwCalPerm::load(call, &scope, &cw).await?;
    let can_read = perm.ask(|p| {
        if class == "Assignment" {
            p.facts.coursework.assignments.get(&id).is_some_and(|a| p.grants(a, user, "read"))
        } else {
            p.facts.coursework.discussion_topics.get(&id).is_some_and(|dt| p.grants(dt, user, "read"))
        }
    }).await?;
    let base = if class == "Announcement" { "DiscussionTopic" } else { class };
    Ok(can_read.then_some((base, title)))
}

async fn notes_create_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let tz = resolve_planner_tz(&call, Some(me)).await?;
    let pool = call.ctx.app.db.default_pool();

    // `if (course_id = create_params.delete(:course_id))`: `permit` drops a
    // list or hash, and a blank string is truthy, so `Course.find("")` 404s
    let course_param = match call.params.value("course_id") {
        None | Some(Param::Null | Param::Bool(false) | Param::List(_) | Param::Hash(_)) => None,
        Some(p) => p.text(),
    };
    let course_id = match course_param {
        None => None,
        Some(s) => {
            let cid = super::find_id(s)?;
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

    let mut title = param_opt_str(&call, "title");
    let mut link_type = None;
    let mut link_id = None;
    if let (Some(raw), Some(kind)) = (
        call.params.get("linked_object_id").filter(|s| !s.trim().is_empty()),
        call.params.get("linked_object_type").filter(|s| !s.trim().is_empty()),
    ) {
        let Some(course) = course_id else {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({"message": "must specify course_id"})));
        };
        let Some(class) = plannable_type_to_class(kind).filter(|c| linked_object_api_type(c).is_some()) else {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({"message": "invalid linked_object_type"})));
        };
        let id = crate::api::find::where_id(raw).ok_or(Fallback::NOT_FOUND)?;
        let Some((base, name)) = planner_link(&call, me, course, class, id).await? else {
            return Ok(unauthorized(&call));
        };
        link_type = Some(base);
        link_id = Some(id);
        title.get_or_insert(name);
    }
    let title = title.unwrap_or_default();
    let details = param_opt_str(&call, "details");
    let todo_raw = param_opt_str(&call, "todo_date");
    // ActiveRecord casts via ISO/planner formats first, then `Time.zone.parse`; unparseable casts to nil.
    let todo_date = match parse_planner_date_in_tz("todo_date", todo_raw.as_deref(), None, false, &tz) {
        Ok(d) => d,
        Err(_) => todo_raw
            .as_deref()
            .and_then(|s| crate::time_parse::zone_parse(&tz, s, call.ctx.clock.now_naive()).ok().flatten()),
    };
    if let Some(res) = planner_note_blank_errors(&call, None, &title, todo_date) {
        return Ok(res);
    }
    let todo_date = todo_date.expect("checked above");

    let now = call.ctx.clock.now_naive();
    let note = match db::create_planner_note(
        pool,
        me,
        &title,
        details.as_deref(),
        course_id,
        todo_date,
        link_type,
        link_id,
        now,
    )
    .await {
        Ok(note) => note,
        Err(canvas_db::Error::Database(e)) if e.is_unique_violation() => {
            return Ok(call.enc.render(StatusCode::BAD_REQUEST, json!({
                "message": "a planner note linked to that object already exists"
            })));
        }
        Err(err) => return Err(crate::api::raised::db_err(err)),
    };
    Ok(call.enc.render(
        StatusCode::CREATED,
        planner_note_json(&note, &call.origin, None).map_err(crate::api::Fallback::after_write)?,
    ))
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
    let tz = resolve_planner_tz(&call, Some(me)).await?;
    let id = super::find_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(note) = db::find_planner_note(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut course_id = note.course_id;
    // `params.permit(:course_id)` keeps only a scalar
    let course_param = call.params.value("course_id").filter(|p| !matches!(p, Param::List(_) | Param::Hash(_)));
    if let Some(raw) = course_param {
        // `note.course_id != course_id`: a String param never equals the
        // Integer column, a JSON number does by value
        let unchanged = match raw {
            Param::Num(n) => note.course_id.is_some_and(|c| n.parse::<f64>().is_ok_and(|n| n == c as f64)),
            Param::Null => note.course_id.is_none(),
            _ => false,
        };
        if note.linked_object_id.is_some() && !unchanged {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "course_id cannot be changed for linked planner notes" }),
            )));
        }
        let new_cid = match raw.text().filter(|_| !raw.blank() && *raw != Param::Bool(false)) {
            Some(s) => Some(super::find_id(s)?),
            None => None,
        };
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
    let details = if has_param(&call, "details") {
        param_opt_str(&call, "details")
    } else {
        note.details.clone()
    };
    let todo_date = if has_param(&call, "todo_date") {
        let raw = param_opt_str(&call, "todo_date");
        match parse_planner_date_in_tz("todo_date", raw.as_deref(), None, false, &tz) {
            Ok(d) => d,
            Err(_) => raw
                .as_deref()
                .and_then(|s| crate::time_parse::zone_parse(&tz, s, call.ctx.clock.now_naive()).ok().flatten()),
        }
    } else {
        note.todo_date
    };
    if let Some(res) = planner_note_blank_errors(&call, note.linked_object_type.as_deref(), &title, todo_date) {
        return Ok(res);
    }
    let todo_date = todo_date.expect("checked above");
    // `note.update` with no changed attribute writes nothing
    if note.title.as_deref() == Some(title.as_str())
        && note.details == details
        && note.course_id == course_id
        && note.todo_date == Some(todo_date)
    {
        return Ok(call.json(planner_note_json(&note, &call.origin, Some(&raw_id))?));
    }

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
    Ok(call.json(
        planner_note_json(&updated, &call.origin, Some(&raw_id)).map_err(crate::api::Fallback::after_write)?,
    ))
}

pub async fn notes_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| notes_destroy_action(call, id)).await
}

pub async fn notes_method_override(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("put") | Some("patch") => notes_update_action(call, id).await,
            Some("delete") => notes_destroy_action(call, id).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

async fn notes_destroy_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let id = super::find_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_planner_note(pool, me, id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let deleted = db::soft_delete_planner_note(pool, id, call.ctx.clock.now_naive()).await?;
    Ok(call.json(
        planner_note_json(&deleted, &call.origin, Some(&raw_id)).map_err(crate::api::Fallback::after_write)?,
    ))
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
    // a relation `find` casts the id like `where(id:)` ("1abc" is 1)
    let id = crate::routes::users::where_id(&raw_id);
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

/// `PlannerApiHelper#sync_module_requirement_done(item, user, complete)`:
/// only for a `ContextModuleItem` with exactly one must_mark_done tag.
async fn sync_module_requirement_done(
    call: &Call,
    ruby_class: &str,
    id: i64,
    me: i64,
    complete: bool,
) -> Result<(), Fallback> {
    // assignment subclasses tag as `Assignment` (`AbstractAssignment.polymorphic_name`)
    let content_type = match ruby_class {
        "Assignment" | "SubAssignment" | "PeerReviewSubAssignment" => "Assignment",
        "DiscussionTopic" | "Announcement" => "DiscussionTopic",
        "WikiPage" | "Quizzes::Quiz" => ruby_class,
        _ => return Ok(()),
    };
    let pool = call.ctx.app.db.default_pool();
    let mut doneable = Vec::new();
    for (tag_id, cm_id, reqs) in db::module_tags_with_requirements(pool, content_type, id).await? {
        let Some(cm_id) = cm_id else {
            return Err(Fallback::nil_method("completion_requirements"));
        };
        let reqs = canvas_db::modules_rows::parse_completion_requirements(reqs.as_deref())
            .map_err(api::raised::stored_yaml)?;
        if reqs.iter().any(|r| r.id == tag_id && r.kind == "must_mark_done") {
            doneable.push((cm_id, tag_id));
        }
    }
    let [(cm_id, tag_id)] = doneable[..] else {
        return Ok(());
    };
    crate::routes::modules::progression::sync_module_requirement_done(call, cm_id, tag_id, me, complete).await
}

pub async fn overrides_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, overrides_create_action).await
}

async fn overrides_create_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `PLANNABLE_TYPES[params[:plannable_type]].constantize`: any other value is nil
    let Some(ruby_class) = call.params.get("plannable_type").and_then(plannable_type_to_class) else {
        return Err(Fallback::nil_method("constantize"));
    };
    let pid_str = match call.params.value("plannable_id") {
        // `.find(nil)` / non-scalar id
        None | Some(crate::api::Param::Null) => return Err(Fallback::NOT_FOUND),
        Some(p) => match p.text() {
            Some(s) => s.to_string(),
            None => return Err(Fallback::NOT_FOUND),
        },
    };
    let pid = super::find_id(&pid_str)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(meta) = db::resolve_plannable_for_override(pool, ruby_class, pid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let marked_complete = value_to_bool(&call.params, "marked_complete");
    let dismissed = value_to_bool(&call.params, "dismissed");
    sync_module_requirement_done(&call, ruby_class, pid, me, marked_complete).await?;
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
        // write-safety: the failed insert wrote nothing; matches Rails uniqueness validation 400
        Err(canvas_db::Error::Database(e)) if e.is_unique_violation() => Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            crate::api::error::record_errors(&[("plannable_id", "has already been taken", "taken")]),
        ))),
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
    let id = crate::routes::users::where_id(&raw_id);
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    let marked_complete = value_to_bool(&call.params, "marked_complete");
    let dismissed = value_to_bool(&call.params, "dismissed");
    sync_module_requirement_done(&call, &ov.plannable_type, ov.plannable_id, me, marked_complete).await?;
    // `save` with nothing changed (the `link_to_*` callbacks included) writes nothing
    let unchanged = ov.marked_complete == Some(marked_complete)
        && ov.dismissed == Some(dismissed)
        && meta
            .as_ref()
            .is_some_and(|m| m.canonical_type == ov.plannable_type && m.canonical_id == ov.plannable_id);
    let updated = if unchanged {
        ov
    } else {
        db::update_planner_override(pool, id, marked_complete, dismissed, call.ctx.clock.now_naive()).await?
    };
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
    let id = crate::routes::users::where_id(&raw_id);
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

/// `@user.enabled_account_calendars & @user.all_account_calendars` ids.
async fn enabled_account_calendar_ids(pool: &canvas_db::PgPool, user_id: i64) -> Result<Vec<i64>, Fallback> {
    let all = canvas_db::calendar_rows::user_all_account_calendars(pool, user_id).await?;
    if all.is_empty() {
        return Ok(vec![]);
    }
    let user = canvas_db::calendar_rows::users_by_ids(pool, &[user_id])
        .await?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    let pref: HashSet<i64> = crate::routes::calendar::get_enabled_account_calendar_ids(pool, &user)
        .await?
        .into_iter()
        .collect();
    Ok(all
        .iter()
        .filter(|a| pref.contains(&a.id) || a.account_calendar_subscription_type == "auto")
        .map(|a| a.id)
        .collect())
}

/// AssignmentsHelper#student_peer_review_url and Submission::ShowPresenter.
pub(super) fn peer_review_path(
    course: i64,
    assignment: i64,
    user: i64,
    assignment_page: bool,
    anonymous_id: Option<&str>,
) -> String {
    let base = format!("/courses/{course}/assignments/{assignment}");
    match (assignment_page, anonymous_id) {
        (true, Some(id)) => format!("{base}?anonymous_asset_id={id}"),
        (true, None) => format!("{base}?reviewee_id={user}"),
        (false, Some(id)) => format!("{base}/anonymous_submissions/{id}"),
        (false, None) => format!("{base}/submissions/{user}"),
    }
}
